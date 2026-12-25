//! The small scenes of the season in an empty editor and an empty chat (`ca_core::season` says which belongs to a day,
//! `docs/scenes.md` the rest).
//!
//! A scene is a strip of 420 by 160 in the largest free room beside the editor's words, or in what is free under the
//! chat's box, never over any words, and in no layout but its own. It is a still picture. While the pointer is over it
//! a little of it moves, for [`HOVER`] at most; a press plays its next step. Both go by the window's clock (`anim.rs`),
//! so a scene at rest arms no timer and asks for no frame. A key let go, or the window going behind, ends the movement
//! at once.
//!
//! Which day it is, is read as the window starts and comes to the front, and never in a test: there no scene is
//! shown but one picked (`codeArena.scenes.pick`).

mod bake;
mod system;

use std::rc::Rc;
use std::time::{Duration, Instant};

use ca_core::season::art::{Art, Toy};
use ca_core::season::{self, Choice, Day, Scene};
use floem::event::EventListener;
use floem::ext_event::create_ext_action;
use floem::kurbo::{Circle, Point, Rect, Size};
use floem::reactive::{
    Memo, RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo, create_rw_signal,
    with_scope,
};
use floem::style::CursorStyle;
use floem::views::{Decorators, empty, label};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer;
use serde_json::{Value, json};

use crate::commands::{add, command};
use crate::state::{Send, Ui};
use crate::widgets::{popup, quick, tip, toast};
use crate::{accessibility, anim, settings};
use bake::{Baked, Key};
/// The system's own switch for less motion; none where it cannot be asked. It starts a program.
pub(crate) use system::less as less_motion_of_system;

/// Plays the scene's next step, as a press on it does.
pub const PLAY: &str = "codeArena.scenes.play";
/// Chooses a scene, by the day, or none.
pub const CHOOSE: &str = "codeArena.scenes.choose";
/// No scene for the rest of the day.
pub const NOT_TODAY: &str = "codeArena.scenes.notToday";
/// No scene until one is asked for.
pub const NOT_YET: &str = "codeArena.scenes.notUntilISay";
/// `codeArena.scenes.show` off.
pub const OFF: &str = "codeArena.scenes.off";

/// A scene's size in its own pixels.
const SIZE: Size = Size::new(420.0, 160.0);
/// The least free room one is shown in: as wide as this, and high enough for the smallest it is drawn at.
const LEAST: Size = Size::new(300.0, 112.0);
/// The smallest share of its own size a scene is drawn at, where the room is low: under it nothing can be made out.
const SMALLEST: f64 = 0.6;
/// What stays free at the room's far end, beside [`APART`].
const EDGE: f64 = 4.0;
/// What stays free between a scene and the words.
const APART: f64 = 12.0;
/// The ticks (tenths of a second) it moves while the pointer is over it, at most.
const HOVER: u32 = 120;
/// The ticks it moves after a press.
const PRESS: u32 = 20;
/// The ticks in which what a press brings comes to its place.
const ARRIVE: u32 = 5;
/// The ticks in which a movement grows and fades away.
const FADE: u32 = 6;
/// How long what the system said is taken for true.
const ASK_AGAIN: Duration = Duration::from_secs(600);

/// An empty place a scene may stand in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The editor with no file open.
    Editor,
    /// The chat with no thread yet: what is free under its box and its cards.
    Chat,
}

/// The scene shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    scene: &'static Scene,
    /// Whether it can be played with: not on a smaller day of mourning, nor where its picture alone is wanted.
    toy: bool,
}

/// What says whether a scene is shown, and which.
#[derive(Clone, Debug, Default)]
struct Asked {
    /// `codeArena.scenes.show`.
    show: String,
    choice: Choice,
    /// The person's day and hour; none: not known (a test).
    now: Option<(Day, u8)>,
    at: season::Where,
    /// The day the person wants none, or `told`: none until they ask for one.
    not: String,
    /// What the picker is at: a scene's id, empty for the day's, or `off`.
    preview: Option<String>,
    /// Less motion is wanted, or a theme for eyes that need contrast: no scene comes by itself.
    plain: bool,
    /// Whether the system has said where it is and whether less is to move: until then none comes by itself.
    known: bool,
}

/// The scene for all of it.
fn decide(a: &Asked) -> Option<Shown> {
    let still = a.show == "still";
    let mut choice = a.choice.clone();
    match a.preview.as_deref() {
        Some("off") => return None,
        Some(id) => choice.pick = id.into(),
        None => {
            let today = a.now.map(|(day, _)| day.to_string());
            if a.show == "off" || a.not == "told" || (!a.not.is_empty() && Some(&a.not) == today.as_ref()) {
                return None;
            }
        }
    }
    if let Some(scene) = season::find(choice.pick.trim()) {
        return Some(Shown { scene, toy: !still });
    }
    if (a.plain && a.preview.is_none()) || !a.known {
        return None;
    }
    let (day, hour) = a.now?;
    let today = season::on(day, hour, &a.at, &choice)?;
    Some(Shown { scene: today.scene, toy: !still && !today.still })
}

/// Where a scene stands in an empty place, and how large.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strip {
    x: f64,
    y: f64,
    /// Of its own size.
    share: f64,
}

impl Strip {
    fn rect(self) -> Rect {
        Rect::from_origin_size((self.x, self.y), SIZE * self.share)
    }
}

/// The strip in a place of this size whose words are at `words`: at the foot of the larger room over or under them,
/// in the middle, smaller where the room is narrow or low (a laptop's window, an editor over a terminal). None where
/// neither has room for the smallest.
fn strip_in(place: Size, words: Option<Rect>) -> Option<Strip> {
    let words = words.unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
    let (above, below) = (words.y0, place.height - words.y1);
    // At the foot of the place it stands on its edge; over the words it keeps its distance to them.
    let (room, foot) = if below >= above { (below, place.height) } else { (above, words.y0 - APART) };
    if room < LEAST.height || place.width < LEAST.width {
        return None;
    }
    // By twentieths, so that a pane being made wider does not have it drawn again at every pixel.
    let fits = (place.width / SIZE.width).min((room - APART - EDGE) / SIZE.height).min(1.0);
    let share = (fits * 20.0 + 1e-9).floor() / 20.0;
    if share < SMALLEST {
        return None;
    }
    let x = ((place.width - SIZE.width * share) / 2.0).round();
    Some(Strip { x, y: (foot - SIZE.height * share).round(), share })
}

/// How far a movement is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Run {
    /// Ticks since it began.
    gone: u32,
    /// Ticks until it ends; 0: at rest.
    left: u32,
    /// Ticks since what the last press brought began to come; [`ARRIVE`] and more: it is there.
    came: u32,
    /// Of what is left, what a press gave: it goes on when the pointer leaves.
    press: u32,
}

const REST: Run = Run { gone: 0, left: 0, came: ARRIVE, press: 0 };

/// The scenes' state in a window.
#[derive(Clone, Copy)]
struct Scenes {
    /// The person's day and hour.
    now: RwSignal<Option<(Day, u8)>>,
    system: RwSignal<system::Said>,
    /// When the system was asked last; none: the window has not started (a test).
    asked: RwSignal<Option<Instant>>,
    /// As the driver keeps it: [`Asked::not`].
    not: RwSignal<String>,
    /// Whether the person's settings are known: until then no scene flashes up that they turned off.
    told: RwSignal<bool>,
    /// Whether the driver has said what it keeps: until then none flashes up that the person put away.
    heard: RwSignal<bool>,
    /// Whether the system has answered: until then none comes by itself, for a place or a motion not yet known.
    answered: RwSignal<bool>,
    /// Whether the window is in front.
    front: RwSignal<bool>,
    preview: RwSignal<Option<String>>,
    /// Whether the picker is open.
    picking: RwSignal<bool>,
    shown: Memo<Option<Shown>>,
    /// The step a scene was left at.
    step: RwSignal<(&'static str, usize)>,
    /// The pieces the last press brought.
    fresh: RwSignal<Vec<usize>>,
    run: RwSignal<Run>,
    /// Whether the clock's next tick is waited for.
    ticking: RwSignal<bool>,
    /// The empty editor with room for a scene: the empty chat then has none.
    editor: RwSignal<Option<ViewId>>,
    /// The empty chat with room for one.
    chat: RwSignal<Option<ViewId>>,
    baked: RwSignal<Option<Rc<Baked>>>,
    /// What is being drawn off the window's thread.
    baking: RwSignal<Option<Key>>,
}

impl crate::ext::State for Scenes {
    fn new(ui: Ui) -> Scenes {
        let s = ui.scope;
        let show = settings::memo(ui, "codeArena.scenes.show", || None);
        let region = settings::memo(ui, "codeArena.scenes.region", || None);
        let days = settings::memo(ui, "codeArena.scenes.days", || None);
        let pick = settings::memo(ui, "codeArena.scenes.pick", || None);
        let contrast = settings::memo(ui, "codeArena.accessibility.contrast", || None);
        let now = s.create_rw_signal(None);
        let system = s.create_rw_signal(system::Said::default());
        let not = s.create_rw_signal(String::new());
        let told = s.create_rw_signal(false);
        let heard = s.create_rw_signal(false);
        let answered = s.create_rw_signal(false);
        let preview = s.create_rw_signal(None::<String>);
        let text = |v: Value| v.as_str().unwrap_or("").to_string();
        let shown = create_memo(move |_| {
            let asked = Asked {
                show: text(show.get()),
                choice: Choice {
                    region: text(region.get()),
                    days: days.get().as_array().into_iter().flatten().cloned().map(text).collect(),
                    pick: text(pick.get()),
                },
                now: now.get(),
                at: system.with(|s| s.at.clone()),
                not: not.get(),
                preview: preview.get(),
                plain: less_motion(ui, &system.get())
                    || contrast.get().as_str() == Some("more")
                    || spoken_over(ui, CONTRAST)
                    || strong_theme(ui),
                known: answered.get(),
            };
            (told.get() && heard.get()).then(|| decide(&asked)).flatten()
        });
        Scenes {
            now,
            system,
            asked: s.create_rw_signal(None),
            not,
            told,
            heard,
            answered,
            front: s.create_rw_signal(true),
            preview,
            picking: s.create_rw_signal(false),
            shown,
            step: s.create_rw_signal(("", 0)),
            fresh: s.create_rw_signal(Vec::new()),
            run: s.create_rw_signal(REST),
            ticking: s.create_rw_signal(false),
            editor: s.create_rw_signal(None),
            chat: s.create_rw_signal(None),
            baked: s.create_rw_signal(None),
            baking: s.create_rw_signal(None),
        }
    }
}

/// The settings of motion and contrast: a project's files may set them too.
const MOTION: &str = "workbench.reduceMotion";
const CONTRAST: &str = "codeArena.accessibility.contrast";

/// Whether the setting or the system's own switch asks for less motion, or a project's file speaks over what the
/// person set themselves. Followed.
fn less_motion(ui: Ui, system: &system::Said) -> bool {
    accessibility::still(ui) || system.less == Some(true) || spoken_over(ui, MOTION)
}

/// Whether the value in force of `key` is a project's and not the person's own: what they asked for themselves is
/// then not known here, and a folder they opened does not get to say that more may move or less contrast will do.
/// Followed.
fn spoken_over(ui: Ui, key: &str) -> bool {
    ui.state::<settings::Settings>().said.with(|said| {
        let from = said.sources.get(key).and_then(Value::as_str).unwrap_or("");
        let own = from.is_empty() || from == said.user_file || from == "flag" || from == "managed";
        !(own || from.starts_with("env:"))
    })
}

/// Whether the theme is one for eyes that need contrast. Followed (by the colours, which change with the theme).
fn strong_theme(ui: Ui) -> bool {
    ui.colors.track();
    crate::theme_menu::theme(ui).kind().starts_with("hc")
}

/// The day and the hour of the person's own clock.
fn clock() -> Option<(Day, u8)> {
    let now = chrono::Local::now();
    let day = Day::parse(&now.format("%Y-%m-%d").to_string())?;
    Some((day, now.format("%H").to_string().parse().ok()?))
}

/// The window has started: the day is read and the system is asked, off this thread. Never called in a test.
pub fn start(ui: Ui) {
    look(ui);
    ask(ui);
}

/// The day and the hour, read again.
fn look(ui: Ui) {
    let s = ui.state::<Scenes>();
    let now = clock();
    if s.now.get_untracked() != now {
        s.now.set(now);
    }
}

/// Asks the system where it is and whether less is to move.
fn ask(ui: Ui) {
    let s = ui.state::<Scenes>();
    s.asked.set(Some(Instant::now()));
    let done = create_ext_action(ui.scope, move |said: system::Said| {
        if s.system.with_untracked(|had| *had != said) {
            s.system.set(said);
        }
        if !s.answered.get_untracked() {
            s.answered.set(true);
        }
    });
    std::thread::spawn(move || done(system::ask()));
}

/// The window came to the front, or went behind.
fn in_front(ui: Ui, front: bool) {
    let s = ui.state::<Scenes>();
    s.front.set(front);
    if !front {
        return rest(ui);
    }
    // (In a test the window never starts: no day is read.)
    if let Some(asked) = s.asked.get_untracked() {
        look(ui);
        if asked.elapsed() > ASK_AGAIN {
            ask(ui);
        }
    }
}

/// A key was let go somewhere in the window: what moves stops.
pub fn typed(ui: Ui) {
    rest(ui);
}

fn rest(ui: Ui) {
    let s = ui.state::<Scenes>();
    if s.run.get_untracked() != REST {
        s.run.set(REST);
    }
}

/// Moves for `ticks` more.
fn move_on(ui: Ui, ticks: u32, press: bool) {
    let s = ui.state::<Scenes>();
    s.run.update(|r| {
        if r.left == 0 {
            *r = REST;
        }
        r.left = r.left.max(ticks);
        if press {
            (r.came, r.press) = (0, ticks);
        }
    });
    if !s.ticking.get_untracked() {
        s.ticking.set(true);
        anim::after(ui, 1, move || tick(ui));
    }
}

/// A tick of the window's clock: the next one is waited for only while something still moves.
fn tick(ui: Ui) {
    let s = ui.state::<Scenes>();
    let mut r = s.run.get_untracked();
    if r.left > 0 {
        r = Run {
            gone: r.gone + 1,
            left: r.left - 1,
            came: (r.came + 1).min(ARRIVE),
            press: r.press.saturating_sub(1),
        };
        s.run.set(if r.left == 0 { REST } else { r });
    }
    let on = r.left > 0;
    s.ticking.set(on);
    if on {
        anim::after(ui, 1, move || tick(ui));
    }
}

/// The pointer came over the scene. Where the system could not say whether less is to move, nothing moves by itself.
fn over(ui: Ui) {
    let s = ui.state::<Scenes>();
    let may = s.system.with_untracked(|y| y.less == Some(false) && !less_motion(ui, y));
    if may && s.front.get_untracked() && s.shown.get_untracked().is_some_and(|x| x.toy) {
        move_on(ui, HOVER, false);
    }
}

/// The pointer left it: only what a press began goes on.
fn away(ui: Ui) {
    let s = ui.state::<Scenes>();
    let r = s.run.get_untracked();
    if r.left > r.press {
        s.run.set(if r.press == 0 { REST } else { Run { left: r.press, ..r } });
    }
}

/// The step the scene is at: as it was left, else its whole picture.
fn step_of(ui: Ui, art: &Art, id: &str) -> usize {
    let (of, step) = ui.state::<Scenes>().step.get();
    if of == id && step < art.steps.len() { step } else { art.still }
}

/// Whether the scene is where the person can see it.
fn in_sight(ui: Ui) -> bool {
    let s = ui.state::<Scenes>();
    let there = |id: Option<ViewId>| id.is_some_and(|id| !id.is_hidden_recursive());
    s.shown.get_untracked().is_some() && (there(s.editor.get_untracked()) || there(s.chat.get_untracked()))
}

/// The next step of the scene, the first again after the last.
fn play(ui: Ui) {
    let s = ui.state::<Scenes>();
    let Some(shown) = s.shown.get_untracked().filter(|x| x.toy) else { return };
    let Some(art) = bake::art_of(shown.scene.id) else { return };
    let was = floem::reactive::untrack(|| step_of(ui, &art, shown.scene.id));
    let next = (was + 1) % art.steps.len();
    let came = art.steps[next].iter().copied().filter(|p| !art.steps[was].contains(p)).collect();
    s.fresh.set(came);
    s.step.set((shown.scene.id, next));
    if floem::reactive::untrack(|| less_motion(ui, &s.system.get_untracked())) {
        rest(ui);
    } else {
        move_on(ui, PRESS, true);
    }
}

/// None for the rest of the day (`until` none), or until the person says (`told`), or again (`now`).
fn not(ui: Ui, send: &Send, until: Option<&str>) {
    let s = ui.state::<Scenes>();
    let today = s.now.get_untracked().map(|(day, _)| day.to_string()).unwrap_or_default();
    let id = s.shown.get_untracked().map(|x| x.scene.id).unwrap_or_default();
    let mut said = json!({"type": "scene_not_today", "day": today, "id": id});
    if let Some(until) = until {
        said["until"] = json!(until);
    }
    // Said at once here; the driver keeps it, and tells the others.
    s.not.set(match until {
        Some("now") => String::new(),
        Some(_) => "told".into(),
        None => today,
    });
    rest(ui);
    send(said);
    if until != Some("now") {
        toast::info(ui, if until.is_some() { GONE_UNTIL } else { GONE_TODAY });
    }
}

const GONE_TODAY: &str =
    "No scene until tomorrow. \u{201c}Scene: Choose a Scene\u{201d} in the Command Palette brings one back.";
const GONE_UNTIL: &str = "No scene until you choose one: \u{201c}Scene: Choose a Scene\u{201d} in the Command Palette.";

fn set(send: &Send, key: &str, value: &str) {
    send(json!({"type": "set_setting", "key": key, "value": value}));
}

/// A day as the picker says it: `18 March 2027`.
fn said(day: Day) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let month = MONTHS.get(usize::from(day.month).saturating_sub(1)).copied().unwrap_or_default();
    format!("{} {month} {}", day.day, day.year)
}

/// The picker's rows: the day's, none, and every scene with the next day it comes by itself.
fn rows(a: &Asked) -> Vec<quick::Item> {
    let by_day = decide(&Asked { preview: Some(String::new()), ..a.clone() });
    let mut out = vec![
        quick::item("", "By the Day").description(&match by_day {
            Some(x) => format!("now: {}", x.scene.name),
            None => "now: none".to_string(),
        }),
        quick::item("off", "Off").description("no scene on any day"),
    ];
    let choice = Choice { pick: String::new(), ..a.choice.clone() };
    for scene in season::all() {
        let group = match scene.group {
            "persian" => "persian days",
            "chinese" => "chinese days",
            _ => "everywhere",
        };
        let row = quick::item(scene.id, scene.name).group(group);
        out.push(match a.now.map(|(day, _)| (day, season::next_for(scene, day, &a.at, &choice))) {
            Some((today, Some(next))) if next == today => row.description("comes by itself today"),
            Some((_, Some(next))) => row.description(&format!("comes by itself on {}", said(next))),
            Some((_, None)) => row.description("only when chosen, where you are"),
            None => row,
        });
    }
    out
}

/// The picker: the scene lit is shown, Escape puts back the one before.
fn choose(ui: Ui, send: &Send) {
    let s = ui.state::<Scenes>();
    let days = settings::now(ui, "codeArena.scenes.days", None);
    let asked = Asked {
        show: settings::text(ui, "codeArena.scenes.show", None),
        choice: Choice {
            region: settings::text(ui, "codeArena.scenes.region", None),
            days: days.as_array().into_iter().flatten().filter_map(|d| d.as_str().map(String::from)).collect(),
            pick: settings::text(ui, "codeArena.scenes.pick", None),
        },
        now: s.now.get_untracked(),
        at: s.system.with_untracked(|y| y.at.clone()),
        known: s.answered.get_untracked(),
        ..Asked::default()
    };
    let at = if asked.show == "off" { "off".to_string() } else { asked.choice.pick.clone() };
    s.picking.set(true);
    let send = send.clone();
    quick::pick("Choose a Scene (Up/Down Keys to Preview)")
        .placeholder("The small scene in an empty editor and an empty chat")
        .items(rows(&asked))
        .active(&at)
        .on_active(move |item| {
            let id = item.map(|i| i.id.clone());
            if s.preview.get_untracked() != id {
                rest(ui);
                s.preview.set(id);
            }
        })
        .open(ui, move |taken| {
            s.picking.set(false);
            let Some(taken) = taken else { return s.preview.set(None) };
            // The one taken stays until the settings say it, so the one before does not show between.
            let same = taken.id == at && s.not.with_untracked(String::is_empty);
            s.preview.set((!same).then(|| taken.id.clone()));
            if taken.id == "off" {
                return set(&send, "codeArena.scenes.show", "off");
            }
            if asked.show == "off" {
                set(&send, "codeArena.scenes.show", "on");
            }
            // One chosen by hand is wanted now, whatever was said before.
            if !s.not.with_untracked(String::is_empty) {
                not(ui, &send, Some("now"));
            }
            if taken.id != asked.choice.pick {
                set(&send, "codeArena.scenes.pick", &taken.id);
            } else if asked.show != "off" {
                s.preview.set(None);
            }
        });
}

/// A right click on the scene.
fn menu(ui: Ui) -> Vec<popup::Item> {
    let runs = move |id: &'static str| {
        move || {
            if let Some(send) = ui.out.get_untracked() {
                crate::commands::run(ui, &send, id);
            }
        }
    };
    let toy = ui.state::<Scenes>().shown.get_untracked().is_some_and(|x| x.toy);
    vec![
        popup::entry("Play a Step", runs(PLAY)).enabled(toy).into(),
        popup::entry("Another Scene...", runs(CHOOSE)).into(),
        popup::line(),
        popup::entry("Not Today", runs(NOT_TODAY)).into(),
        popup::entry("Not Until I Say", runs(NOT_YET)).into(),
        popup::entry("Scenes Off", runs(OFF)).into(),
    ]
}

/// What lies behind the words of `place`: over its whole room, out of the layout of the words beside it.
pub fn layer(ui: Ui, place: Place) -> AnyView {
    let s = ui.state::<Scenes>();
    let strip = create_rw_signal(None::<Strip>);
    let id = ViewId::new();
    let seen = move || {
        let here = place == Place::Editor || s.editor.get().is_none();
        strip.get().filter(|_| here).zip(s.shown.get())
    };
    let seen = create_memo(move |_| seen());
    // What is at rest is as it was: a scene that goes, or another in its place, begins still.
    create_effect(move |before: Option<Option<&'static str>>| {
        let now = seen.get().map(|(_, x)| x.scene.id);
        if before.is_some_and(|b| b != now) {
            rest(ui);
        }
        now
    });
    let picture = tip::tooltip(picture(ui, place, seen), move || {
        label(move || seen.get().map(|(_, x)| x.scene.name.to_string()).unwrap_or_default())
    })
    .style(move |s| match seen.get() {
        Some((strip, shown)) => {
            let r = strip.rect();
            let s = s.absolute().inset_left(r.x0).inset_top(r.y0).width(r.width()).height(r.height());
            if shown.toy { s.cursor(CursorStyle::Pointer) } else { s }
        }
        None => s.hide(),
    });
    id.set_children(vec![picture.into_any()]);
    Layer { id, ui, place, strip }
        .on_cleanup(move || {
            for there in [s.editor, s.chat] {
                if there.try_get_untracked() == Some(Some(id)) {
                    there.set(None);
                }
            }
            // Gone as it moved (a first message sent by a press beside the box): nothing ticks on for it.
            if s.run.try_get_untracked().is_some_and(|r| r != REST) {
                s.run.set(REST);
            }
        })
        .style(|s| s.absolute().inset(0.0))
        .into_any()
}

/// The room of an empty place: it finds where its words are each time the window is laid out, and gives the scene
/// what they leave.
struct Layer {
    id: ViewId,
    ui: Ui,
    place: Place,
    strip: RwSignal<Option<Strip>>,
}

impl View for Layer {
    fn id(&self) -> ViewId {
        self.id
    }

    fn compute_layout(&mut self, cx: &mut floem::context::ComputeLayoutCx) -> Option<Rect> {
        let s = self.ui.state::<Scenes>();
        let size = self.id.get_size().unwrap_or_default();
        let strip = strip_in(size, words_beside(self.id, size));
        if self.strip.get_untracked() != strip {
            self.strip.set(strip);
        }
        let mine = if self.place == Place::Editor { s.editor } else { s.chat };
        let there = strip.map(|_| self.id);
        if mine.get_untracked() != there {
            mine.set(there);
        }
        // An editor put away with its scene is not laid out, and cannot say so itself.
        if self.place == Place::Chat && s.editor.get_untracked().is_some_and(|e| e.is_hidden_recursive()) {
            s.editor.set(None);
        }
        let mut rect: Option<Rect> = None;
        for child in self.id.children() {
            if let Some(r) = cx.compute_view_layout(child) {
                rect = Some(rect.map_or(r, |had| had.union(r)));
            }
        }
        rect
    }
}

/// Where the words beside the layer are in its place: the view drawn over it, or what that holds when it only fills
/// the place.
fn words_beside(layer: ViewId, place: Size) -> Option<Rect> {
    let mut words = layer.parent()?.children().into_iter().find(|c| *c != layer)?;
    let mut from = Point::ZERO;
    loop {
        let l = words.get_layout()?;
        let at = from + (f64::from(l.location.x), f64::from(l.location.y));
        let size = Size::new(f64::from(l.size.width), f64::from(l.size.height));
        let fills = size.width >= place.width - 1.0 && size.height >= place.height - 1.0;
        match words.children().as_slice() {
            [only] if fills => (words, from) = (*only, at),
            _ => return Some(Rect::from_origin_size(at, size)),
        }
    }
}

/// The scene itself.
fn picture(ui: Ui, place: Place, seen: Memo<Option<(Strip, Shown)>>) -> impl IntoView {
    let s = ui.state::<Scenes>();
    let id = ViewId::new();
    create_effect(move |_| {
        seen.track();
        s.step.track();
        s.run.track();
        s.baked.track();
        ui.colors.track();
        id.request_paint();
    });
    Picture { id, ui, seen, drawn: None }
        .on_event_cont(EventListener::PointerEnter, move |_| over(ui))
        .on_event_cont(EventListener::PointerLeave, move |_| away(ui))
        // On, so that a menu left open closes and the pane is the one in use, as by a press on the words' room.
        .on_event_cont(EventListener::PointerDown, move |e| {
            if let floem::event::Event::PointerDown(p) = e
                && p.button.is_primary()
            {
                play(ui);
                if place == Place::Chat {
                    crate::agent::composer::keep_keys(ui);
                }
            }
        })
        .on_secondary_click_stop(move |e| popup::open(ui, popup::At::pointer(id, e), menu(ui)))
        .style(|s| s.size_full())
}

struct Picture {
    id: ViewId,
    ui: Ui,
    seen: Memo<Option<(Strip, Shown)>>,
    /// What the last frame drew.
    drawn: Option<Key>,
}

impl View for Picture {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut floem::context::PaintCx) {
        let s = self.ui.state::<Scenes>();
        let Some((strip, shown)) = self.seen.get_untracked() else { return };
        let Some(art) = bake::art_of(shown.scene.id) else { return };
        let (colors, device) = (self.ui.colors.get_untracked(), cx.scale());
        // With the most contrast a scene chosen by hand is drawn in the text's own colour.
        let strong = floem::reactive::untrack(|| strong_theme(self.ui));
        let tint = if strong { colors.fg } else { colors.desc };
        let key = Key::of(shown.scene.id, strip.share * device, tint);
        let baked = s.baked.get_untracked().filter(|b| b.key.id == key.id && b.key.scale == key.scale);
        if baked.as_ref().is_none_or(|b| b.key != key) {
            // The one in another colour stays until this one is drawn.
            bake_soon(self.ui, key);
        }
        let Some(baked) = baked else { return };
        let run = s.run.get_untracked();
        let step = floem::reactive::untrack(|| step_of(self.ui, &art, shown.scene.id));
        let pieces = s.fresh.with_untracked(|fresh| placed(&art, step, run, fresh));
        for (n, at) in pieces {
            let Some(p) = baked.pieces.get(n).and_then(Option::as_ref) else { continue };
            // Drawn at the origin of a moved drawing: the software renderer lays a picture from the origin,
            // whatever the place it is given.
            cx.save();
            cx.offset(((at.x * strip.share).round(), (at.y * strip.share).round()));
            let size = Rect::new(0.0, 0.0, f64::from(p.width) / device, f64::from(p.height) / device);
            cx.draw_img(floem_renderer::Img { img: p.image.clone(), hash: &p.hash }, size);
            cx.restore();
        }
        let of = art.moves.color.as_deref().and_then(crate::colors::hex).unwrap_or(tint);
        for d in dots(&art, run) {
            let place = Point::new(d.at.x * strip.share, d.at.y * strip.share);
            cx.fill(&Circle::new(place, d.radius * strip.share), of.multiply_alpha(d.seen), 0.0);
        }
        // Where the pictures a graphics card holds have to make room first, new ones are missing from one frame.
        if self.drawn != Some(baked.key) {
            self.drawn = Some(baked.key);
            let id = self.id;
            floem::action::after_paint(move || id.request_paint());
        }
    }
}

/// Draws `key`'s pieces off this thread, unless they are being drawn already.
fn bake_soon(ui: Ui, key: Key) {
    let s = ui.state::<Scenes>();
    if s.baking.get_untracked() == Some(key) {
        return;
    }
    s.baking.set(Some(key));
    let done = create_ext_action(ui.scope, move |baked: Baked| {
        // The last one wanted is the one kept.
        if s.baking.get_untracked() == Some(baked.key) {
            s.baking.set(None);
            s.baked.set(Some(Rc::new(baked)));
        }
    });
    std::thread::spawn(move || done(bake::bake(key)));
}

/// How much of a movement there is: it grows as it begins and fades as it ends.
fn strength(run: Run) -> f64 {
    f64::from(run.gone.min(run.left).min(FADE)) / f64::from(FADE)
}

/// The pieces of a step and where each is now, in the scene's own pixels.
fn placed(art: &Art, step: usize, run: Run, fresh: &[usize]) -> Vec<(usize, Point)> {
    let m = &art.moves;
    let mut out = Vec::new();
    for &n in art.steps.get(step).into_iter().flatten() {
        let Some(p) = art.pieces.get(n) else { continue };
        let mut at = Point::new(p.x, p.y);
        if run.left > 0 && run.came < ARRIVE && fresh.contains(&n) {
            let far = 1.0 - f64::from(run.came) / f64::from(ARRIVE);
            // What is built is set down, what is let go rises; a colour and a light are there at once.
            at.y += far
                * far
                * match art.toy {
                    Toy::Build => -12.0,
                    Toy::Release => 22.0,
                    _ => 0.0,
                };
        }
        if run.left > 0 && m.pieces.contains(&n) {
            let (x, y) = sway(art, n, run.gone);
            at += (x * strength(run), y * strength(run));
        }
        // Never out of its strip: over the words nothing is drawn.
        at.x = at.x.clamp(0.0, SIZE.width - p.w);
        at.y = at.y.clamp(0.0, SIZE.height - p.h);
        out.push((n, at));
    }
    out
}

/// How far a piece that sways or trembles is from its place at a tick, each at its own time.
fn sway(art: &Art, n: usize, tick: u32) -> (f64, f64) {
    let m = &art.moves;
    let [x, y] = m.reach;
    match m.kind {
        // A slow round: `speed` tenths of a turn a second.
        Toy::Fly => {
            let turn = std::f64::consts::TAU * (f64::from(tick) * m.speed / 100.0 + 0.37 * n as f64);
            (x * turn.sin(), y * (turn * 2.0).sin())
        }
        // A flame's tremble: another place `speed` times a second.
        Toy::Light => {
            let beat = (f64::from(tick) * m.speed / 10.0).floor() as u64 + 7 * n as u64;
            let one = |k: u64| (spread(beat.wrapping_mul(2) + k) * 2.0 - 1.0).round();
            (x * one(0), y * one(1))
        }
        _ => (0.0, 0.0),
    }
}

/// A dot that falls or rises.
struct Dot {
    at: Point,
    radius: f64,
    /// How much of it is seen, 0 to 1.
    seen: f32,
}

/// How far apart one dot is from the one before, across and down, as parts of the room: two numbers of which no
/// multiples make a row, so the dots lie evenly and in no lines.
const ACROSS: f64 = 0.754_877_666_246_692_7;
const DOWN: f64 = 0.569_840_290_998_053_2;

/// The dots at a tick: none at rest. The same ones each time, by their number.
fn dots(art: &Art, run: Run) -> Vec<Dot> {
    let m = &art.moves;
    let up = match m.kind {
        Toy::Scatter => false,
        Toy::Release => true,
        _ => return Vec::new(),
    };
    if run.left == 0 {
        return Vec::new();
    }
    let [x, y, w, h] = m.area;
    let seconds = f64::from(run.gone) / 10.0;
    (0..m.count as u64)
        .map(|n| {
            let own = 0.7 + 0.6 * spread(n);
            let gone = (n as f64 * DOWN + seconds * m.speed * own / h).fract();
            let side = 3.0 * (seconds * 1.3 + n as f64).sin();
            let radius = 1.0 + 0.8 * spread(n + 5);
            // It comes and goes softly at the ends of its way.
            let edge = (gone.min(1.0 - gone) * 8.0).min(1.0);
            let down = if up { 1.0 - gone } else { gone };
            Dot {
                at: Point::new(
                    (x + (n as f64 * ACROSS).fract() * w + side).clamp(x + radius, x + w - radius),
                    y + down * h,
                ),
                radius,
                seen: (0.75 * edge * strength(run)) as f32,
            }
        })
        .collect()
}

/// A number from 0 to 1 for each whole one, evenly spread (the golden ratio's parts).
fn spread(n: u64) -> f64 {
    (n as f64 * 0.618_033_988_749_895).fract()
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, _send: &Send) {
    add(command(PLAY, "Scene", "Play a Step", |ui, _| {
        if in_sight(ui) && ui.state::<Scenes>().shown.get_untracked().is_some_and(|x| x.toy) {
            play(ui);
        } else {
            toast::info(ui, "No scene to play with is in sight: they are in an empty editor and an empty chat.");
        }
    }));
    add(command(CHOOSE, "Scene", "Choose a Scene...", choose));
    add(command(NOT_TODAY, "Scene", "Not Today", |ui, send| not(ui, send, None)));
    add(command(NOT_YET, "Scene", "Not Until I Say", |ui, send| not(ui, send, Some("told"))));
    add(command(OFF, "Scene", "Scenes Off", |_, send| set(send, "codeArena.scenes.show", "off")));
    // What hears the window come to the front and go behind; it takes no room.
    crate::layers::add(crate::layers::Place::Over, "scenes.front", 0, |ui, _| {
        empty()
            .on_event_cont(EventListener::WindowGotFocus, move |_| in_front(ui, true))
            .on_event_cont(EventListener::WindowLostFocus, move |_| in_front(ui, false))
            .style(|s| s.absolute().width(0.0).height(0.0))
            .into_any()
    });
    // A key held down in the chat's box is let go only later: what is typed there stops the movement at once.
    with_scope(ui.scope, || {
        create_effect(move |before: Option<()>| {
            ui.draft.track();
            if before.is_some() {
                rest(ui);
            }
        })
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let s = ui.state::<Scenes>();
    let not = match m["type"].as_str() {
        Some("settings") => {
            if !s.told.get_untracked() {
                s.told.set(true);
            }
            if !s.picking.get_untracked() && s.preview.with_untracked(Option::is_some) {
                s.preview.set(None);
            }
            return false;
        }
        // (An older driver says nothing of it.)
        Some("state") => {
            if !s.heard.get_untracked() {
                s.heard.set(true);
            }
            &m["scenes"]["not"]
        }
        Some("scene_quiet") => &m["not"],
        _ => return false,
    };
    if let Some(not) = not.as_str().filter(|n| s.not.with_untracked(|had| had != n)) {
        s.not.set(not.to_string());
    }
    m["type"] == "scene_quiet"
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use floem::action::timers_armed;

    use super::*;

    fn sender() -> (Send, Rc<RefCell<Vec<Value>>>) {
        let said = Rc::new(RefCell::new(Vec::new()));
        let to = said.clone();
        (Rc::new(move |v: Value| to.borrow_mut().push(v)), said)
    }

    /// A window whose person has these settings, and whose system says `less`: the driver and the system have spoken.
    fn window(settings: Value, less: Option<bool>) -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let (ui, send, said) = unheard(json!({"values": settings}));
        take(ui, &json!({"type": "state", "scenes": {"not": ""}}), &send);
        ui.state::<Scenes>().system.update(|y| y.less = less);
        ui.state::<Scenes>().answered.set(true);
        (ui, send, said)
    }

    /// A window that was told its settings (`values`, and `sources` and `files` where given) and nothing else yet.
    fn unheard(settings: Value) -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let (send, said) = sender();
        register(ui, &send);
        let mut m =
            json!({"type": "settings", "values": {}, "by_lang": {}, "sources": {}, "problems": [], "files": {}});
        for (key, value) in settings.as_object().into_iter().flatten() {
            m[key] = value.clone();
        }
        crate::settings::take(ui, &m, &send);
        take(ui, &m, &send);
        (ui, send, said)
    }

    fn shown(ui: Ui) -> Option<&'static str> {
        ui.state::<Scenes>().shown.get_untracked().map(|x| x.scene.id)
    }

    fn oslo(less: Option<bool>) -> system::Said {
        system::Said { at: season::Where { zone: "Europe/Oslo".into(), ..season::Where::default() }, less }
    }

    fn day(text: &str) -> Option<(Day, u8)> {
        Day::parse(text).map(|d| (d, 9))
    }

    fn asked(day_of: &str) -> Asked {
        let at = season::Where { zone: "Asia/Tehran".into(), ..season::Where::default() };
        Asked { show: "on".into(), now: day(day_of), at, known: true, ..Asked::default() }
    }

    #[test]
    fn a_scene_is_shown_by_the_settings_the_day_and_what_the_person_said() {
        let id = |a: &Asked| decide(a).map(|x| (x.scene.id, x.toy));
        let a = asked("2027-03-21");
        assert_eq!(id(&a), Some(("nowruz", true)));
        assert_eq!(id(&Asked { show: "still".into(), ..a.clone() }), Some(("nowruz", false)));
        assert_eq!(id(&Asked { show: "off".into(), ..a.clone() }), None);
        assert_eq!(id(&Asked { not: "2027-03-21".into(), ..a.clone() }), None);
        assert_eq!(id(&Asked { not: "2027-03-20".into(), ..a.clone() }), Some(("nowruz", true)), "the day is over");
        assert_eq!(id(&Asked { not: "told".into(), ..a.clone() }), None);
        // The smaller day of mourning: the picture alone.
        assert_eq!(id(&asked("2028-03-22")), Some(("nowruz", false)));
        // Less motion or more contrast: none by itself, one chosen is there.
        assert_eq!(id(&Asked { plain: true, ..a.clone() }), None);
        let pick = Choice { pick: "kite".into(), ..Choice::default() };
        assert_eq!(id(&Asked { plain: true, choice: pick.clone(), ..a.clone() }), Some(("kite", true)));
        // Before the system has said where it is and what may move, only a chosen one.
        assert_eq!(id(&Asked { known: false, ..a.clone() }), None);
        assert_eq!(id(&Asked { known: false, choice: pick.clone(), ..a.clone() }), Some(("kite", true)));
        // Without a day (a test, a window not started) only a chosen one.
        assert_eq!(id(&Asked { now: None, ..a.clone() }), None);
        assert_eq!(id(&Asked { now: None, choice: pick.clone(), ..a.clone() }), Some(("kite", true)));
        // The picker's row shows over all of that.
        let over = |p: &str| Asked { preview: Some(p.into()), show: "off".into(), not: "told".into(), ..a.clone() };
        assert_eq!(id(&over("yalda")), Some(("yalda", true)));
        assert_eq!(id(&over("")), Some(("nowruz", true)));
        assert_eq!(id(&Asked { preview: Some("off".into()), choice: pick, ..a }), None);
    }

    #[test]
    fn no_scene_is_shown_before_the_settings_are_known_nor_in_a_test_that_picks_none() {
        let ui = Ui::new();
        let (send, _) = sender();
        register(ui, &send);
        ui.state::<Scenes>().now.set(day("2027-01-15"));
        assert_eq!(shown(ui), None);
        let (ui, ..) = window(json!({}), Some(false));
        assert_eq!(shown(ui), None, "the date shows in a test");
        let (ui, ..) = window(json!({"codeArena.scenes.pick": "winter"}), Some(false));
        assert_eq!(shown(ui), Some("winter"));
    }

    /// The settings come when they are asked for, what the driver keeps with the session's state, and the system's
    /// answer from a thread: in any order. Nothing is shown that one of them would have kept away.
    #[test]
    fn nothing_flashes_up_before_the_driver_and_the_system_have_spoken() {
        let (ui, send, _) = unheard(json!({"values": {"codeArena.scenes.pick": "winter"}}));
        assert_eq!(shown(ui), None, "the person may have said: not until I say");
        take(ui, &json!({"type": "state", "scenes": {"not": "told"}}), &send);
        assert_eq!(shown(ui), None);
        let (ui, send, _) = unheard(json!({"values": {"codeArena.scenes.pick": "winter"}}));
        take(ui, &json!({"type": "state"}), &send);
        assert_eq!(shown(ui), Some("winter"), "an older driver keeps nothing, and says so by its state");
        // By the day: a place nobody knows yet has the north's winter, and where the person is there may be no snow.
        let (ui, send, _) = unheard(json!({}));
        let s = ui.state::<Scenes>();
        s.now.set(day("2027-01-15"));
        take(ui, &json!({"type": "state", "scenes": {"not": ""}}), &send);
        assert_eq!(shown(ui), None, "the system has not said where it is");
        let dubai = season::Where { zone: "Asia/Dubai".into(), ..season::Where::default() };
        s.system.set(system::Said { at: dubai, less: Some(false) });
        s.answered.set(true);
        assert_eq!(shown(ui), None);
        s.system.set(oslo(Some(false)));
        assert_eq!(shown(ui), Some("winter"));
    }

    /// What decides in the window itself, from its settings to the scene: each of these alone keeps away a scene that
    /// comes by itself, and leaves one the person chose.
    #[test]
    fn less_motion_and_more_contrast_keep_away_a_scene_that_comes_by_itself() {
        let by_day = |settings: Value, less: Option<bool>, pick: bool| {
            let mut settings = settings;
            if pick {
                settings["values"]["codeArena.scenes.pick"] = json!("kite");
            }
            let (ui, send, _) = unheard(settings);
            let s = ui.state::<Scenes>();
            take(ui, &json!({"type": "state", "scenes": {"not": ""}}), &send);
            s.now.set(day("2027-01-15"));
            s.system.set(oslo(less));
            s.answered.set(true);
            ui
        };
        assert_eq!(shown(by_day(json!({}), Some(false), false)), Some("winter"));
        assert_eq!(shown(by_day(json!({}), None, false)), Some("winter"), "a system that cannot be asked");
        let mine =
            json!({"user": "/home/me/.config/code-arena/settings.json", "project": "/work/.code-arena/settings.json"});
        let from =
            |key: &str, value: &str, file: &str| json!({"values": {key: value}, "sources": {key: file}, "files": mine});
        for (why, settings, less) in [
            ("the system's switch", json!({}), Some(true)),
            ("the setting", json!({"values": {MOTION: "on"}}), Some(false)),
            ("more contrast", json!({"values": {CONTRAST: "more"}}), Some(false)),
            // A folder's own file says that all may move, or that no more contrast is needed: whatever the person set
            // for themselves is not known here, so it is taken that they asked.
            ("a project's motion", from(MOTION, "auto", "/work/.vscode/settings.json"), Some(false)),
            ("a project's contrast", from(CONTRAST, "standard", "/work/.code-arena/settings.json"), Some(false)),
        ] {
            assert_eq!(shown(by_day(settings.clone(), less, false)), None, "{why}");
            assert_eq!(shown(by_day(settings, less, true)), Some("kite"), "{why}: one chosen");
        }
        // The person's own file saying the same is their word.
        let own = from(MOTION, "auto", "/home/me/.config/code-arena/settings.json");
        assert_eq!(shown(by_day(own, Some(false), false)), Some("winter"));
        // Under a project's word on motion a chosen scene stands still: the pointer moves nothing, a press shows its step.
        let ui = by_day(from(MOTION, "auto", "/work/.vscode/settings.json"), Some(false), true);
        let start = timers_armed();
        over(ui);
        play(ui);
        assert_eq!((timers_armed(), ui.state::<Scenes>().run.get_untracked()), (start, REST));
    }

    #[test]
    fn a_scene_stands_in_the_free_room_and_keeps_its_distance_to_the_words() {
        for (w, h) in [(1600.0, 1200.0), (900.0, 800.0), (420.0, 760.0), (333.0, 900.0), (300.0, 740.0)] {
            // The editor's words are in the middle, the chat's at the foot.
            for words in [
                Rect::from_center_size((w / 2.0, h / 2.0), (280.0, 380.0)),
                Rect::new(16.0, h - 90.0, w - 16.0, h - 10.0),
            ] {
                let strip = strip_in(Size::new(w, h), Some(words)).unwrap_or_else(|| panic!("{w}x{h}: no room"));
                let r = strip.rect();
                assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= w && r.y1 <= h, "{w}x{h}: {r:?}");
                assert!(r.y0 >= words.y1 + APART || r.y1 <= words.y0 - APART, "{w}x{h}: {r:?} at {words:?}");
                assert_eq!((r.x0.fract(), r.y0.fract()), (0.0, 0.0), "whole pixels");
            }
        }
        // Too narrow, too low, or filled by its words: none.
        let words = |h: f64| Some(Rect::new(0.0, h - 90.0, 200.0, h - 10.0));
        assert_eq!(strip_in(Size::new(299.0, 900.0), words(900.0)), None);
        assert_eq!(strip_in(Size::new(500.0, 201.0), words(201.0)), None);
        assert_eq!(strip_in(Size::new(500.0, 202.0), words(202.0)).map(|s| s.share), Some(SMALLEST));
        // A low room has it smaller, whole and at its distance; one high enough has it at its own size.
        for (h, share) in [(202.0, 0.6), (230.0, 0.75), (265.0, 0.95), (266.0, 1.0), (900.0, 1.0)] {
            let strip = strip_in(Size::new(500.0, h), words(h)).unwrap_or_else(|| panic!("{h}: no room"));
            let r = strip.rect();
            assert_eq!(strip.share, share, "{h}");
            assert!(r.y0 >= EDGE && r.y1 <= h - 90.0 - APART, "{h}: {r:?}");
        }
        assert_eq!(strip_in(Size::new(500.0, 300.0), Some(Rect::new(0.0, -20.0, 500.0, 320.0))), None);
    }

    #[test]
    fn a_scene_at_rest_arms_no_timer_and_moves_no_longer_than_it_may() {
        let (ui, ..) = window(json!({"codeArena.scenes.pick": "winter"}), Some(false));
        let s = ui.state::<Scenes>();
        let start = timers_armed();
        take(ui, &json!({"type": "state", "scenes": {"not": ""}}), &sender().0);
        in_front(ui, true);
        assert_eq!(timers_armed(), start, "a scene at rest arms a timer");
        // The pointer over it: one timer, and a rest after twelve seconds though it stays.
        over(ui);
        assert_eq!(timers_armed(), start + 1);
        let mut ticks = 0;
        while s.ticking.get_untracked() {
            tick(ui);
            ticks += 1;
            assert!(ticks <= HOVER, "it goes on moving");
        }
        assert_eq!((ticks, s.run.get_untracked()), (HOVER, REST));
        // It leaves: at rest. A press goes on for its two seconds.
        over(ui);
        tick(ui);
        away(ui);
        assert_eq!(s.run.get_untracked(), REST);
        play(ui);
        over(ui);
        tick(ui);
        away(ui);
        assert_eq!(s.run.get_untracked().left, PRESS - 1);
        // A key, words typed in the chat, the window going behind: at rest at once, and the clock with it.
        typed(ui);
        assert_eq!(s.run.get_untracked(), REST);
        tick(ui);
        assert!(!s.ticking.get_untracked());
        over(ui);
        ui.draft.set("fix".into());
        assert_eq!(s.run.get_untracked(), REST);
        over(ui);
        in_front(ui, false);
        assert_eq!(s.run.get_untracked(), REST);
        over(ui);
        assert_eq!(s.run.get_untracked(), REST, "it moves in a window behind another");
    }

    #[test]
    fn with_less_motion_nothing_moves_and_a_press_shows_the_next_step_at_once() {
        let pick = json!({"codeArena.scenes.pick": "winter"});
        let set = json!({"codeArena.scenes.pick": "winter", "workbench.reduceMotion": "on"});
        for (settings, less) in [(pick.clone(), Some(true)), (set, Some(false))] {
            let (ui, ..) = window(settings, less);
            let s = ui.state::<Scenes>();
            let start = timers_armed();
            over(ui);
            play(ui);
            assert_eq!((timers_armed(), s.run.get_untracked()), (start, REST));
            assert_eq!(s.step.get_untracked(), ("winter", 0), "from the whole picture to its beginning");
        }
        // A system that cannot be asked: nothing by itself, but what a press brings comes moving.
        let (ui, ..) = window(pick, None);
        let start = timers_armed();
        over(ui);
        assert_eq!(timers_armed(), start);
        play(ui);
        assert_eq!(timers_armed(), start + 1);
        // The picture alone has no play.
        let still = json!({"codeArena.scenes.pick": "winter", "codeArena.scenes.show": "still"});
        let (ui, ..) = window(still, Some(false));
        play(ui);
        over(ui);
        assert_eq!(ui.state::<Scenes>().run.get_untracked(), REST);
    }

    #[test]
    fn every_scene_is_whole_at_rest_and_stays_in_its_strip_as_it_moves() {
        for scene in season::all() {
            let art = bake::art_of(scene.id).expect("its art");
            for (n, step) in art.steps.iter().enumerate() {
                let was = n.checked_sub(1).unwrap_or(art.steps.len() - 1);
                let fresh: Vec<usize> = step.iter().copied().filter(|p| !art.steps[was].contains(p)).collect();
                let still = placed(&art, n, REST, &fresh);
                let own = |n: usize| Point::new(art.pieces[n].x, art.pieces[n].y);
                assert!(still.iter().all(|(n, at)| *at == own(*n)) && dots(&art, REST).is_empty(), "{}", scene.id);
                for gone in 0..HOVER {
                    let run = Run { gone, left: HOVER - gone, came: gone.min(ARRIVE), press: 0 };
                    for (n, at) in placed(&art, n, run, &fresh) {
                        let p = &art.pieces[n];
                        let inside =
                            at.x >= 0.0 && at.y >= 0.0 && at.x + p.w <= SIZE.width && at.y + p.h <= SIZE.height;
                        assert!(inside, "{} {n} at {gone}: {at:?}", scene.id);
                    }
                    for d in dots(&art, run) {
                        let r = Rect::from_center_size(d.at, (d.radius * 2.0, d.radius * 2.0));
                        let inside = r.x0 >= 0.0 && r.y0 >= -2.0 && r.x1 <= SIZE.width && r.y1 <= SIZE.height;
                        assert!(inside && (0.0..=1.0).contains(&d.seen), "{} at {gone}: {:?}", scene.id, d.at);
                    }
                }
            }
        }
    }

    #[test]
    fn what_the_person_says_goes_to_the_driver_and_the_drivers_word_comes_back() {
        let (ui, send, said) = window(json!({"codeArena.scenes.pick": "winter"}), Some(false));
        let s = ui.state::<Scenes>();
        s.now.set(day("2027-01-15"));
        let last = || said.borrow().last().cloned().unwrap_or_default();
        assert!(crate::commands::run(ui, &send, NOT_TODAY));
        assert_eq!(last(), json!({"type": "scene_not_today", "day": "2027-01-15", "id": "winter"}));
        assert_eq!(s.shown.get_untracked(), None);
        // The next day it is there again.
        s.now.set(day("2027-01-16"));
        assert!(s.shown.get_untracked().is_some());
        assert!(crate::commands::run(ui, &send, NOT_YET));
        assert_eq!(last()["until"], "told");
        s.now.set(day("2027-01-17"));
        assert_eq!(s.shown.get_untracked(), None);
        // Another window said "again".
        assert!(take(ui, &json!({"type": "scene_quiet", "not": ""}), &send));
        assert!(s.shown.get_untracked().is_some());
        assert!(crate::commands::run(ui, &send, OFF));
        assert_eq!(last(), json!({"type": "set_setting", "key": "codeArena.scenes.show", "value": "off"}));
        // An older driver's state, without a word of the scenes, changes nothing.
        s.not.set("told".into());
        assert!(!take(ui, &json!({"type": "state"}), &send));
        assert_eq!(s.not.get_untracked(), "told");
    }

    #[test]
    fn the_picker_lists_every_scene_with_its_next_day_and_never_a_greeting() {
        let rows = rows(&asked("2027-03-18"));
        assert_eq!(rows.len(), season::all().len() + 2);
        let of = |id: &str| rows.iter().find(|r| r.id == id).expect("a row").description.clone();
        assert_eq!(of(""), "now: Nowruz");
        assert_eq!(of("nowruz"), "comes by itself today");
        assert_eq!(of("kite"), "comes by itself on 2 April 2027");
        assert_eq!(of("lunar"), "only when chosen, where you are");
        assert!(rows.iter().all(|r| !r.label.contains("Happy")));
    }
}
