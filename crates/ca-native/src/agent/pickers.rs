//! The input's pickers, as VS Code's chat input has them: the mode and the model, each a button opening a menu over
//! itself.
//!
//! What they offer is the session's (`state`: `models` and `model_info`, `thinking_levels`, `modes`), with the
//! window's own lists when a session says none. The model's menu is a compact one (`model_menu.rs` makes its rows):
//! the models, one row each with a muted line under the name when there is a word to say of it, a check by the one
//! in force, "More models" past five, and the model's levels of thinking as one section while it thinks; nothing
//! else (Team Mode is in the Tools menu, the other providers in their own dialog). A model that is not loaded and
//! does not load when asked cannot be chosen. The model's button says its name and a chevron.
//!
//! The pickers work while a turn runs. The mode is the session's at once, from the turn's next call (its `status`
//! says so while the turn runs); the model and the thinking are taken when the turn ends (`deferred`), so until the
//! session's `status` says them the button shows what was chosen and the menu says it applies to the next turn.

use std::rc::Rc;

use floem::event::EventListener;
use floem::keyboard::{Key, NamedKey};
use floem::kurbo::Rect;
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::{CursorStyle, Position, TextOverflow};
use floem::views::{Decorators, container, dyn_stack, empty, h_stack, label, scroll, stack, text_input, v_stack};
use floem::{AnyView, IntoView, View, ViewId};
use serde_json::{Value, json};

use super::model_menu::{self, Row};
use super::slots;
use crate::icons::icon;
use crate::state::{Picker, Send, Ui};
use crate::widgets::look::{self, Lift};
use crate::widgets::{popup, pressable, toast};

/// A menu's width: the least, and the mode's and the model's, whose rows say more of each choice.
const MENU_LEAST: f64 = 160.0;
const MENU_LONG: f64 = 300.0;
/// How wide the other models' menu is, beside the first.
const MENU_MORE: f64 = 260.0;
/// How wide a pill's words may be before they are cut: a long model id's. A short name is never cut.
const PILL_WORDS: f64 = 200.0;

/// The modes the session takes (what runs without asking), and how much it may think, when a session says none. A
/// safe Python run (run_code) is contained on Linux only: there it runs unasked in auto-edit mode and runs in plan
/// mode.
const MODES: &[(&str, &str)] = &[
    ("ask", "Edits and commands ask first"),
    (
        "auto-edit",
        if cfg!(target_os = "linux") {
            "File edits and safe Python run without asking; commands ask"
        } else {
            "File edits run without asking; commands ask"
        },
    ),
    (
        "plan",
        if cfg!(target_os = "linux") {
            "Read-only and safe Python; no edits, no commands"
        } else {
            "Read-only: no edits, no commands"
        },
    ),
    ("yolo", "Nothing asks: edits and commands run at once"),
];
pub(super) const THINKING: &[&str] = &["default", "off", "low", "medium", "high", "xhigh"];

/// The value of a row that is a heading only (never a level or a model), and of the one that opens the other models.
const HEADING: &str = "\u{0}heading";
const MORE: &str = "\u{0}more";

/// What the menus say while a turn runs: of the model and the thinking, and of the mode.
const NEXT_TURN: &str = "Applies to the next turn";
const NEXT_CALL: &str = "Applies from the agent's next call";
/// What choosing Yolo warns of.
const YOLO_WARNING: &str = "Yolo mode: edits and commands now run without asking. Choose Ask to be asked again.";

/// A model as the session describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelRow {
    pub id: String,
    /// The line the menu says under its name, when the session says one.
    pub description: Option<String>,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
    /// It is sent pictures though nothing tells that it sees them, and what comes of it is told.
    pub vision_unsaid: bool,
    /// Beside it: its list says that it does not see them.
    pub vision_doubted: bool,
    /// What came of the pictures it was sent: taken, or refused (none: it was sent none yet).
    pub vision_learned: Option<bool>,
    /// Whether it is loaded now (none: not said), and whether it is loaded when asked for.
    pub loaded: Option<bool>,
    pub on_request: bool,
    /// The levels of thinking it offers beside Default, each with its name (empty: the level's word); none: the
    /// session did not say (the window's own list then).
    pub levels: Option<Vec<(String, String)>>,
    /// The level Default sends it (Arena's default level), when the session says one.
    pub default_thinking: Option<String>,
}

impl ModelRow {
    fn from_json(v: &Value) -> Option<ModelRow> {
        let flag = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
        Some(ModelRow {
            id: v["id"].as_str()?.to_string(),
            description: v["description"].as_str().map(|d| d.trim().lines().next().unwrap_or("").to_string()),
            tools: flag("tools", true),
            thinking: flag("thinking", true),
            vision: flag("vision", false),
            vision_unsaid: flag("vision_unsaid", false),
            vision_doubted: !flag("vision_listed", true),
            vision_learned: v["vision_learned"].as_bool(),
            loaded: v["loaded"].as_bool(),
            on_request: flag("on_request", false),
            levels: v["levels"].as_array().map(|a| {
                a.iter()
                    .filter_map(|l| {
                        Some((l["level"].as_str()?.to_string(), l["label"].as_str().unwrap_or("").to_string()))
                    })
                    .collect()
            }),
            default_thinking: v["default_thinking"].as_str().map(str::to_string),
        })
    }

    /// How a level is named for this model: its own name for it, else the word with a capital.
    fn level_name(&self, level: &str) -> String {
        self.levels
            .iter()
            .flatten()
            .find(|(l, name)| l == level && !name.is_empty())
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| capital(level))
    }

    /// Whether it may be chosen: not when it is not loaded and is not loaded when asked.
    fn can_choose(&self) -> bool {
        self.loaded != Some(false) || self.on_request
    }

    /// The line under its name in the menu: what the session says of it, else why it cannot be chosen now; then what
    /// was learned of its sight.
    fn note(&self) -> String {
        let said = match (self.description.as_deref(), self.loaded) {
            (Some(d), _) if !d.is_empty() => d,
            (_, Some(false)) if self.on_request => "Loads when asked",
            (_, Some(false)) => "Not loaded now",
            _ => "",
        };
        let sees = match self.vision_learned {
            Some(true) => "Sees images",
            Some(false) => "Cannot see images",
            None => "",
        };
        let dot = if said.is_empty() || sees.is_empty() { "" } else { " \u{b7} " };
        format!("{said}{dot}{sees}")
    }

    /// The line over the box while pictures wait there for it (none: it sees them, or nothing is said of it).
    fn sight(&self) -> Option<String> {
        match (self.vision, self.vision_unsaid) {
            (false, false) => Some(format!("{} cannot see images: it gets their names only.", self.id)),
            (false, true) if self.vision_doubted => {
                Some(format!("{}'s list says it does not see images. They are sent to find out.", self.id))
            }
            _ => None,
        }
    }
}

/// The pickers' own state: what the session offers, and what was chosen while a turn ran.
#[derive(Clone, Copy)]
pub struct Pickers {
    pub(super) infos: RwSignal<Vec<ModelRow>>,
    levels: RwSignal<Vec<String>>,
    modes: RwSignal<Vec<(String, String)>>,
    /// Chosen while a turn ran, not yet in force: the session takes it when the turn ends.
    pending: RwSignal<Vec<(Picker, String)>>,
    /// The first of the pills on screen: where Tab goes from the box when the toolbar has no menu button.
    first: RwSignal<Option<ViewId>>,
    /// Team mode is on, as the session last said.
    team: RwSignal<bool>,
    /// The models chosen last, the latest first.
    recent: RwSignal<Vec<String>>,
    /// The other models' menu is open beside the first, and the row lit in it.
    more: RwSignal<bool>,
    more_at: RwSignal<usize>,
    /// What was typed in the model menu's search field.
    query: RwSignal<String>,
}

impl crate::ext::State for Pickers {
    fn new(ui: Ui) -> Self {
        Pickers {
            infos: ui.scope.create_rw_signal(Vec::new()),
            levels: ui.scope.create_rw_signal(Vec::new()),
            modes: ui.scope.create_rw_signal(Vec::new()),
            pending: ui.scope.create_rw_signal(Vec::new()),
            first: ui.scope.create_rw_signal(None),
            team: ui.scope.create_rw_signal(false),
            recent: ui.scope.create_rw_signal(Vec::new()),
            more: ui.scope.create_rw_signal(false),
            more_at: ui.scope.create_rw_signal(0),
            query: ui.scope.create_rw_signal(String::new()),
        }
    }
}

/// Gives the keys to the pills: Tab from a box with no menu button goes to the first of them, and on from there as Tab does.
pub fn focus_first(ui: Ui) -> bool {
    match ui.state::<Pickers>().first.get_untracked() {
        Some(id) => {
            id.request_focus_within();
            true
        }
        None => false,
    }
}

/// Whether the model chosen calls tools, as the gateway described it (one it did not describe does). Tracked: a view
/// that reads it follows the model.
pub fn calls_tools(ui: Ui) -> bool {
    let model = ui.model.get();
    ui.state::<Pickers>().infos.with(|all| all.iter().find(|m| m.id == model).is_none_or(|m| m.tools))
}

/// Whether a message of the session says another model than `seen` last held, or the same with another window: what
/// the session says of its tools is another list then. `seen` takes it.
pub fn moved_on(m: &Value, seen: RwSignal<(String, u64)>) -> bool {
    let (Some(model), Some(size)) = (m["model"].as_str(), m["context"]["size"].as_u64()) else { return false };
    let was = seen.get_untracked();
    if was.0 == model && was.1 == size {
        return false;
    }
    seen.set((model.to_string(), size));
    !was.0.is_empty()
}

/// Whether a model thinks, as the session describes it (one it did not describe does). Tracked.
pub fn model_thinks(ui: Ui, model: &str) -> bool {
    ui.state::<Pickers>().infos.with(|i| thinks(i, model))
}

/// Whether a `status` is said while a turn runs: it leaves the window out, and its model and thinking are those chosen
/// last, which the next turn takes.
pub fn of_the_next_turn(ui: Ui, m: &Value) -> bool {
    m["running"] == true && m["context"].is_null() && !ui.model.with_untracked(String::is_empty)
}

/// The model a message sent now goes to: the one chosen, but the one that answers while Enter joins its turn.
pub fn next_reader(ui: Ui) -> String {
    let joins = ui.running.get() && {
        let bar = ui.state::<super::queue_bar::Bar>();
        bar.knows.get() && !bar.enter_queues.get()
    };
    if joins { ui.model.get() } else { current(ui, Picker::Model) }
}

/// The models asked again: they are looked at, and their server may say something else of them by now.
fn look(send: &Send) {
    send(json!({"type": "models"}));
}

/// How a row's name is drawn: the mode that lets everything run in red, the read-only one in the accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tone {
    Plain,
    Danger,
    Accent,
}

fn tone(which: Picker, v: &str) -> Tone {
    match (which, v) {
        (Picker::Mode, "yolo") => Tone::Danger,
        (Picker::Mode, "plan") => Tone::Accent,
        _ => Tone::Plain,
    }
}

/// The colour a tone draws with, `plain` for the plain one.
fn tone_color(c: &crate::colors::Colors, tone: Tone, plain: Color) -> Color {
    match tone {
        Tone::Plain => plain,
        Tone::Danger => c.error,
        Tone::Accent => c.focus,
    }
}

/// One row of a menu.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Opt {
    value: String,
    name: String,
    detail: String,
    enabled: bool,
    /// The picker the row chooses for, when not the menu's own (the levels under the model menu's models); a row of
    /// a heading only is not enabled.
    of: Option<Picker>,
    /// What the row is, when it is not a choice.
    kind: Kind,
    /// The whole name, for a row whose name is cut (its tooltip); none when it is whole.
    tip: String,
}

/// What a row of a menu is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    /// A choice.
    Choice,
    /// A heading only.
    Heading,
    /// The line between two groups.
    Line,
    /// What an empty menu says.
    Muted,
    /// The row that opens the other models.
    More,
}

/// A name with its first letter a capital, as a menu shows it.
pub(super) fn capital(s: &str) -> String {
    let mut rest = s.chars();
    rest.next().map(|c| c.to_uppercase().chain(rest).collect()).unwrap_or_default()
}

/// The choice made for a picker while a turn ran, if one waits.
fn pending_of(list: &[(Picker, String)], which: Picker) -> Option<String> {
    list.iter().find(|(w, _)| *w == which).map(|(_, v)| v.clone())
}

/// What the chips say of the model while pictures wait for it (see [`ModelRow::sight`]); of one the session did not
/// describe, nothing.
pub fn sight(ui: Ui, model: &str) -> Option<String> {
    ui.state::<Pickers>().infos.with(|i| i.iter().find(|m| m.id == model).and_then(ModelRow::sight))
}

/// What a picker has in force, or what was chosen for it while a turn ran.
fn current(ui: Ui, which: Picker) -> String {
    let me = ui.state::<Pickers>();
    if let Some(v) = me.pending.with(|p| pending_of(p, which)) {
        return v;
    }
    match which {
        Picker::Mode => ui.mode.get(),
        Picker::Model => ui.model.get(),
        Picker::Thinking => ui.thinking.get(),
    }
}

/// Whether the model in force thinks: as the session describes it, and yes when it does not say.
fn thinks(infos: &[ModelRow], model: &str) -> bool {
    infos.iter().find(|m| m.id == model).is_none_or(|m| m.thinking)
}

/// The levels a model is offered, Default first, each with its name and what it is said of: its own (as the
/// session says them), else the session's list for every model (`thinking_levels`), else the window's. A level in
/// force it does not offer is listed too, so it is seen.
fn level_options(row: Option<&ModelRow>, theirs: &[String], now: &str) -> Vec<Opt> {
    let row_levels: Option<Vec<String>> = row.and_then(|r| r.levels.as_ref()).map(|l| {
        let mut all = vec!["default".to_string()];
        all.extend(l.iter().map(|(level, _)| level.clone()).filter(|l| l != "default"));
        all
    });
    let mut all: Vec<String> = row_levels.unwrap_or_else(|| {
        if theirs.is_empty() { THINKING.iter().map(|l| l.to_string()).collect() } else { theirs.to_vec() }
    });
    if !now.is_empty() && !all.iter().any(|l| l == now) {
        all.push(now.to_string());
    }
    all.iter()
        .map(|l| {
            let detail = match (l.as_str(), row.and_then(|r| r.default_thinking.as_deref())) {
                ("default", Some(d)) => {
                    format!("Arena's default: {}", row.map(|r| r.level_name(d)).unwrap_or_default())
                }
                ("default", None) => String::new(),
                _ => String::new(),
            };
            Opt {
                value: l.clone(),
                name: row.map(|r| r.level_name(l)).unwrap_or_else(|| capital(l)),
                detail,
                enabled: true,
                of: Some(Picker::Thinking),
                kind: Kind::Choice,
                tip: String::new(),
            }
        })
        .collect()
}

/// What turning team mode on tells: what it does, and what it costs.
const TEAM_ON: &str = "Team mode: for larger tasks the agent plans, splits the work among helpers and checks the result before it answers. Takes longer and uses many more tokens.";

/// The Tools menu's Team Mode: checked while it is on; turned on, it says what it costs.
fn team_rows(ui: Ui, send: &Send) -> Vec<popup::Item> {
    let on = ui.state::<Pickers>().team.get_untracked();
    let send = send.clone();
    vec![
        popup::entry("Team Mode (many more tokens)", move || {
            if !on {
                toast::warning(ui, TEAM_ON);
            }
            send(json!({"type": "team", "on": !on}));
        })
        .checked(on)
        .into(),
    ]
}

/// What it adds to the window's registries, once at start: Team Mode, in the toolbar's Tools menu.
pub fn register(_ui: Ui, _send: &Send) {
    slots::add_menu(slots::Menu::Tools, "team", 40, |ui, send, _| team_rows(ui, send));
}

/// The levels "Answer Again > With Thinking" offers: the model's, by their names (value, name).
pub fn levels_offered(ui: Ui) -> Vec<(String, String)> {
    options(ui, Picker::Thinking).into_iter().map(|o| (o.value, o.name)).collect()
}

/// What a picker offers. The model in force is listed even when the session did not name it among its models.
fn options(ui: Ui, which: Picker) -> Vec<Opt> {
    let me = ui.state::<Pickers>();
    let opt = |value: &str, detail: &str| Opt {
        value: value.to_string(),
        name: capital(value),
        detail: detail.to_string(),
        enabled: true,
        of: None,
        kind: Kind::Choice,
        tip: String::new(),
    };
    match which {
        Picker::Mode => {
            let theirs = me.modes.get_untracked();
            if theirs.is_empty() {
                MODES.iter().map(|(m, d)| opt(m, d)).collect()
            } else {
                theirs.iter().map(|(m, d)| opt(m, d)).collect()
            }
        }
        Picker::Thinking => {
            let model = current(ui, Picker::Model);
            let infos = me.infos.get_untracked();
            let row = infos.iter().find(|m| m.id == model);
            level_options(row, &me.levels.get_untracked(), &current(ui, Picker::Thinking))
                .into_iter()
                .map(|o| Opt { of: None, ..o })
                .collect()
        }
        Picker::Model => match typed_search(ui) {
            Some(words) => {
                rows_of(&model_menu::found(&models_of(ui), &current(ui, Picker::Model), &recent_of(ui), &words))
            }
            None => rows_of(&model_menu_of(ui).top),
        },
    }
}

/// The models as the menu takes them: the gateway's, the one in force too even when the gateway did not name it.
fn models_of(ui: Ui) -> Vec<model_menu::Model> {
    let (mut all, now) = (ui.models.get_untracked(), current(ui, Picker::Model));
    if !now.is_empty() && !all.contains(&now) {
        all.insert(0, now);
    }
    let infos = ui.state::<Pickers>().infos.get_untracked();
    all.into_iter()
        .map(|id| {
            let info = infos.iter().find(|m| m.id == id);
            model_menu::Model {
                note: info.map(ModelRow::note).unwrap_or_default(),
                enabled: info.is_none_or(ModelRow::can_choose),
                id,
            }
        })
        .collect()
}

fn recent_of(ui: Ui) -> Vec<String> {
    ui.state::<Pickers>().recent.get_untracked()
}

/// The model menu's rows: the models, and under them the levels of the model in force while it thinks.
fn model_menu_of(ui: Ui) -> model_menu::Menu {
    let me = ui.state::<Pickers>();
    let (now, infos) = (current(ui, Picker::Model), me.infos.get_untracked());
    let levels = thinks(&infos, &now).then(|| {
        let level = current(ui, Picker::Thinking);
        let rows = level_options(infos.iter().find(|m| m.id == now), &me.levels.get_untracked(), &level)
            .into_iter()
            .map(|o| model_menu::Level { value: o.value, name: o.name, note: o.detail })
            .collect();
        model_menu::Levels { rows, now: level }
    });
    model_menu::build(&models_of(ui), &now, &recent_of(ui), levels.as_ref())
}

/// The words typed in the model menu's search field, when it has one (a list of more than twelve) and they are not
/// empty.
fn typed_search(ui: Ui) -> Option<String> {
    let typed = ui.state::<Pickers>().query.get_untracked();
    (searchable(ui) && !typed.trim().is_empty()).then_some(typed)
}

/// Whether the model menu has a search field.
fn searchable(ui: Ui) -> bool {
    let (all, now) = (ui.models.get_untracked(), current(ui, Picker::Model));
    all.len() + usize::from(!now.is_empty() && !all.contains(&now)) > model_menu::SEARCH_ABOVE
}

/// The models "More models" opens.
fn more_options(ui: Ui) -> Vec<Opt> {
    rows_of(&model_menu_of(ui).more)
}

/// The menu's rows as the pickers' own (the search field is drawn apart).
fn rows_of(rows: &[Row]) -> Vec<Opt> {
    let opt = |value: &str, name: &str, detail: &str, enabled: bool, kind: Kind| Opt {
        value: value.to_string(),
        name: name.to_string(),
        detail: detail.to_string(),
        enabled,
        of: None,
        kind,
        tip: String::new(),
    };
    rows.iter()
        .filter_map(|r| match r {
            Row::Search => None,
            Row::Model { id, name, tip, note, enabled, .. } => {
                Some(Opt { tip: tip.clone(), ..opt(id, name, note, *enabled, Kind::Choice) })
            }
            Row::More { .. } => Some(opt(MORE, "More models", "", true, Kind::More)),
            Row::Line => Some(opt("", "", "", false, Kind::Line)),
            Row::Heading(h) => Some(Opt { of: Some(Picker::Thinking), ..opt(HEADING, h, "", false, Kind::Heading) }),
            Row::Level { value, name, note, .. } => {
                Some(Opt { of: Some(Picker::Thinking), ..opt(value, name, note, true, Kind::Choice) })
            }
            Row::Empty(words) => Some(opt("", words, "", false, Kind::Muted)),
        })
        .collect()
}

/// What tells the session a picker's choice.
fn chosen(which: Picker, v: &str) -> serde_json::Value {
    match which {
        Picker::Mode => json!({"type": "mode", "mode": v}),
        Picker::Model => json!({"type": "model", "model": v}),
        Picker::Thinking => json!({"type": "thinking", "level": v}),
    }
}

/// A picker's choice, made: told to the session, and while a turn runs kept to show until the session says it.
fn choose(ui: Ui, send: &Send, which: Picker, v: &str) {
    if which == Picker::Mode && v == "yolo" && current(ui, which) != "yolo" {
        toast::warning(ui, YOLO_WARNING);
    }
    if which == Picker::Model {
        ui.state::<Pickers>().recent.update(|r| model_menu::remember(r, v));
    }
    // The mode is the session's at once: nothing waits for the turn's end.
    if ui.running.get_untracked() && which != Picker::Mode {
        ui.state::<Pickers>().pending.update(|p| {
            p.retain(|(w, _)| *w != which);
            p.push((which, v.to_string()));
        });
    }
    send(chosen(which, v));
}

/// What a picker has in force, as its pill shows it: the mode with a capital ("Auto-edit", "Yolo"), the model by
/// its id; a choice made while a turn runs until the session takes it.
pub fn shown(ui: Ui, which: Picker) -> String {
    named(which, &current(ui, which))
}

/// The rows a quick pick of a picker offers: its own that can be chosen (not the levels under the models).
fn quick_rows(ui: Ui, which: Picker) -> Vec<Opt> {
    if which == Picker::Model {
        // Every model, in the order the menu lists them (the ones used last first).
        let rows: Vec<Row> = model_menu::ordered(&models_of(ui), &current(ui, which), &recent_of(ui))
            .into_iter()
            .map(|m| Row::Model {
                name: model_menu::clip(&m.id),
                tip: String::new(),
                id: m.id,
                note: m.note,
                checked: false,
                enabled: m.enabled,
            })
            .collect();
        return rows_of(&rows).into_iter().filter(|o| o.enabled).collect();
    }
    options(ui, which).into_iter().filter(|o| o.enabled && o.of.is_none()).collect()
}

/// A picker's choices as a quick pick (the status bar's mode and model open it): the one in force lit, what each
/// is said of dimmed beside it, and the ones that cannot be chosen left out. Taking one is choosing it in the pill.
pub fn quick(ui: Ui, send: &Send, which: Picker) {
    let (title, placeholder) = match which {
        Picker::Mode => ("Agent Mode", "Select how much runs without asking"),
        Picker::Model => {
            look(send);
            ("Agent Model", "Select the agent's model")
        }
        Picker::Thinking => ("Thinking", "Select how much the model thinks"),
    };
    let items: Vec<crate::widgets::quick::Item> = quick_rows(ui, which)
        .into_iter()
        .map(|o| crate::widgets::quick::item(&o.value, &o.name).description(&o.detail))
        .collect();
    let send = send.clone();
    crate::widgets::quick::pick(title)
        .placeholder(match (ui.running.get_untracked(), which) {
            (false, _) => placeholder,
            (true, Picker::Mode) => NEXT_CALL,
            (true, _) => NEXT_TURN,
        })
        .items(items)
        .active(&current(ui, which))
        .open(ui, move |item| {
            if let Some(item) = item
                && item.id != current(ui, which)
            {
                choose(ui, &send, which, &item.id);
            }
        });
}

/// The choices still waited for once the session says what is in force (`status`): one it now has is not; the
/// others still are (at a turn's end it says what it had before it takes those that waited).
fn settled(pending: &[(Picker, String)], status: &Value) -> Vec<(Picker, String)> {
    let said = |which: Picker| {
        let k = match which {
            Picker::Mode => "mode",
            Picker::Model => "model",
            Picker::Thinking => "thinking",
        };
        status[k].as_str().map(str::to_string)
    };
    pending.iter().filter(|(w, v)| said(*w).as_deref() != Some(v.as_str())).cloned().collect()
}

/// The picker a request the session refused was for (`refused{of}`).
fn picker_of(name: &str) -> Option<Picker> {
    match name {
        "mode" => Some(Picker::Mode),
        "model" => Some(Picker::Model),
        "thinking" => Some(Picker::Thinking),
        _ => None,
    }
}

/// One of the input's pickers: what is in force and a chevron, opening its menu over itself. They open while a turn
/// runs too: the choice applies to the next turn. The model's button is its name and a small chevron (the level of
/// thinking is chosen in its menu); the name gives way on a narrow pane but is never cut below eight characters. The
/// mode that lets everything run is red, the read-only one in the accent.
pub(super) fn pill(ui: Ui, which: Picker, anchor: RwSignal<Rect>) -> impl IntoView {
    let t = ui.colors;
    let me = ui.state::<Pickers>();
    // What the model's name always keeps: eight characters (or the whole name, when it is shorter), measured when the
    // model changes and not when the button is drawn.
    let least = create_memo(move |_| {
        if which != Picker::Model {
            return 0.0;
        }
        let eight = "n".repeat(model_menu::BUTTON_LEAST);
        let name = model_menu::button_words(&current(ui, which));
        let words = if name.chars().count() < model_menu::BUTTON_LEAST { name } else { eight };
        crate::widgets::text_width(&words, look::TEXT_SM)
    });
    let view = h_stack((
        label(move || {
            let now = current(ui, which);
            match which {
                Picker::Mode if now.is_empty() => "Agent".to_string(),
                Picker::Thinking if now.is_empty() => "Thinking".to_string(),
                Picker::Thinking => format!("Thinking: {}", capital(&now)),
                Picker::Model => model_menu::button_words(&now),
                _ => named(which, &now),
            }
        })
        .style(move |s| s.min_width(least.get()).max_width(PILL_WORDS).text_ellipsis()),
        // Chosen while a turn runs: it waits for the next turn.
        icon("watch", 12.0)
            .style(move |s| s.apply_if(me.pending.with(|p| pending_of(p, which).is_none()), |s| s.hide())),
        icon("chevron-down", 12.0),
    ));
    let view = view.into_view();
    let id = view.id();
    if which == Picker::Mode {
        me.first.set(Some(id));
    }
    pressable(view, move || {
        if ui.picker.get_untracked() == Some(which) {
            ui.picker.set(None);
            return;
        }
        let now = current(ui, which);
        me.more.set(false);
        me.query.set(String::new());
        ui.picker_at.set(options(ui, which).iter().position(|o| o.value == now && o.kind == Kind::Choice).unwrap_or(0));
        anchor.set(id.layout_rect());
        ui.picker.set(Some(which));
    })
    .style(move |s| {
        let c = t.get();
        let now = current(ui, which);
        let hidden = which == Picker::Thinking;
        let lit = ui.picker.get() == Some(which);
        let s = s
            .gap(2.0)
            .items_center()
            // The toolbar wraps before a pill gives way; the model's name is never cut below `least`.
            .min_width(if which == Picker::Model { least.get() + 2.0 * 6.0 + 2.0 + 12.0 } else { 0.0 })
            .padding_horiz(6.0)
            .height(look::H_MD)
            .border_radius(look::R_MD)
            .font_size(look::TEXT_SM)
            .selectable(false)
            .color(tone_color(&c, tone(which, &now), c.desc))
            .cursor(CursorStyle::Pointer)
            .apply_if(lit, |s| s.background(c.toolbar_hover))
            .hover(|s| s.background(c.toolbar_hover))
            .apply_if(hidden, |s| s.hide());
        look::focus_ring(s, &c)
    })
}

/// An option as the pill names it: a model by its id, the others with a capital.
fn named(which: Picker, v: &str) -> String {
    if which == Picker::Model { v.to_string() } else { capital(v) }
}

/// A row of an open menu, drawn: the check's room, the name (bold for a model) with the line under it, and the arrow
/// of the row that opens the other models. A divider, a heading and the words of an empty menu are not rows to
/// choose. `fly` is a row of the other models' menu, which has its own lit row.
fn row_view(ui: Ui, pick: Rc<dyn Fn(Picker, Opt)>, n: usize, which: Picker, o: Opt, fly: bool) -> AnyView {
    let t = ui.colors;
    let me = ui.state::<Pickers>();
    match o.kind {
        Kind::Line => {
            return empty()
                .style(move |s| {
                    let c = t.get();
                    s.height(1.0).margin_vert(4.0).margin_horiz(4.0).background(c.menu_separator)
                })
                .into_any();
        }
        Kind::Heading | Kind::Muted => {
            let name = o.name.clone();
            return label(move || name.clone())
                .style(move |s| {
                    let c = t.get();
                    s.padding_horiz(14.0)
                        .padding_vert(4.0)
                        .font_size(look::TEXT_SM)
                        .color(c.desc)
                        .apply_if(o.kind == Kind::Muted, |s| s.padding_vert(6.0))
                })
                .into_any();
        }
        _ => {}
    }
    let at = if fly { me.more_at } else { ui.picker_at };
    let (value, enabled, kind, tip) = (o.value.clone(), o.enabled, o.kind, o.tip.clone());
    let (name, detail, tint) = (o.name.clone(), o.detail.clone(), tone(which, &o.value));
    // A level under the models is checked as the thinking in force is.
    let checks = o.of.unwrap_or(which);
    let no_detail = o.detail.is_empty();
    // A model's name is bold; a mode's or a level's is plain, and what is said of a mode wraps (read whole before it
    // is chosen) while a model's line is one line.
    let model = which == Picker::Model && o.of.is_none() && kind == Kind::Choice;
    let one_line = which == Picker::Model;
    let row = h_stack((
        // The check's room is kept on every row, so the names stand level.
        container(
            icon("check", 16.0)
                .style(move |s| s.apply_if(kind != Kind::Choice || current(ui, checks) != value, |s| s.hide())),
        )
        .style(|s| s.width(16.0).height(16.0).flex_shrink(0.0_f32)),
        v_stack((
            label(move || name.clone()).style(move |s| {
                let c = t.get();
                let lit = at.get() == n && enabled;
                s.min_width(0.0)
                    .text_ellipsis()
                    .apply_if(model, |s| s.font_weight(floem::text::Weight::SEMIBOLD))
                    .apply_if(!lit, |s| s.color(tone_color(&c, tint, c.menu_fg)))
            }),
            label(move || detail.clone()).style(move |s| {
                let c = t.get();
                let lit = at.get() == n && enabled;
                s.width_full()
                    .min_width(0.0)
                    .font_size(look::TEXT_SM)
                    .line_height(1.35)
                    .apply_if(one_line, |s| s.text_ellipsis())
                    .apply_if(!one_line, |s| s.text_overflow(TextOverflow::Wrap))
                    .apply_if(!lit, |s| s.color(c.desc))
                    .apply_if(no_detail, |s| s.hide())
            }),
        ))
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).gap(1.0)),
        icon("chevron-right", 14.0).style(move |s| s.apply_if(kind != Kind::More, |s| s.hide())),
    ))
    // On the press: a press takes the keys from the menu, and so would close it before a click.
    .on_event_stop(EventListener::PointerDown, {
        let o = o.clone();
        move |_| pick(which, o.clone())
    })
    .on_event_cont(EventListener::PointerEnter, move |_| {
        if !fly {
            // The other models' menu opens by the row that holds them, and closes as the pointer goes to another.
            me.more.set(kind == Kind::More && enabled);
        }
        if enabled {
            at.set(n)
        }
    })
    .style(move |s| {
        let c = t.get();
        let s = s
            .min_height(look::ROW_MENU)
            .items_start()
            .gap(6.0)
            .padding_horiz(6.0)
            .padding_vert(4.0)
            .margin_horiz(4.0)
            .border_radius(look::R_SM)
            .color(c.menu_fg);
        if enabled {
            s.cursor(CursorStyle::Pointer)
                .apply_if(at.get() == n, |s| s.background(c.menu_selected).color(c.menu_selected_fg))
        } else {
            s.color(crate::widgets::mix(c.menu_fg, c.menu_bg, 0.6))
        }
    });
    // A name that is cut says itself whole when the pointer rests on its row.
    if tip.is_empty() {
        row.into_any()
    } else {
        crate::widgets::tip::tooltip(row, move || {
            label({
                let tip = tip.clone();
                move || tip.clone()
            })
        })
        .into_any()
    }
}

/// The open picker's menu: 26 px items, a check by the one in force and what each is said of dimmed beside it, in a
/// layer over the whole view (so every item is within the view's bounds and takes the pointer), placed over the
/// button that opened it, and a note under them while a turn runs. The model's menu has a search field when its list
/// is longer than twelve, and opens the models past five in a menu beside it. The menu takes the keys while it is
/// open (the arrows, Enter, Escape; Right opens the other models and Left or Escape closes them) and closes on a press
/// anywhere else: in the view, on the layer; elsewhere in the window, by losing the keys. `frame` is the view, whose
/// place in the window is the layer's (a hidden layer has none), and `back` the input, which the keys go back to.
pub(super) fn menu(ui: Ui, send: Send, anchor: RwSignal<Rect>, frame: ViewId, back: ViewId) -> impl IntoView {
    let t = ui.colors;
    let me = ui.state::<Pickers>();
    let asks = send.clone();
    create_effect(move |was: Option<bool>| {
        let open = ui.picker.get() == Some(Picker::Model);
        if open && was == Some(false) {
            look(&asks);
        }
        open
    });
    let close = move || {
        me.more.set(false);
        me.query.set(String::new());
        ui.picker.set(None);
        back.request_focus();
    };
    let pick: Rc<dyn Fn(Picker, Opt)> = Rc::new(move |which, o| {
        match o.kind {
            Kind::More => {
                if o.enabled {
                    me.more_at.set(0);
                    me.more.set(true);
                }
                return;
            }
            Kind::Heading | Kind::Line | Kind::Muted => return,
            Kind::Choice => {}
        }
        let which = o.of.unwrap_or(which);
        if o.enabled && o.value != current(ui, which) {
            close();
            choose(ui, &send, which, &o.value);
        } else if o.enabled {
            close();
        }
    });
    // How wide the open menu is, and where it stands from the view's left.
    let place = move || {
        let (pill, view) = (anchor.get(), frame.layout_rect());
        placed(pill.x0 - view.x0, view.width(), MENU_LONG)
    };
    let across = move || place().1;
    let rows_of_menu = |fly: bool, pick: Rc<dyn Fn(Picker, Opt)>| {
        dyn_stack(
            move || {
                let which = ui.picker.get();
                // Typing in the search field makes the rows again.
                let _ = me.query.get();
                let all = match which {
                    Some(Picker::Model) if fly => {
                        if me.more.get() {
                            more_options(ui)
                        } else {
                            Vec::new()
                        }
                    }
                    Some(w) if !fly => options(ui, w),
                    _ => Vec::new(),
                };
                all.into_iter().enumerate().filter_map(|(n, o)| Some((n, which?, o))).collect::<Vec<_>>()
            },
            |item: &(usize, Picker, Opt)| item.clone(),
            move |(n, which, o): (usize, Picker, Opt)| row_view(ui, pick.clone(), n, which, o, fly),
        )
        .style(move |s| s.flex_col().width(if fly { MENU_MORE - 2.0 } else { across() - 2.0 }).padding_vert(4.0))
    };
    let items = rows_of_menu(false, pick.clone());
    let more_items = rows_of_menu(true, pick.clone());
    // The row the arrows go to from the lit one, in the menu that has them (the other models', while it is open).
    let step = move |by: isize| {
        let Some(which) = ui.picker.get_untracked() else { return };
        let (all, at) = if which == Picker::Model && me.more.get_untracked() {
            (more_options(ui), me.more_at)
        } else {
            (options(ui, which), ui.picker_at)
        };
        if let Some(next) = stepped(&all, at.get_untracked(), by) {
            at.set(next);
        }
    };
    // The search field: there only for a list of more than twelve models.
    let search = text_input(me.query).placeholder("Search models").style(move |s| {
        let c = t.get();
        let on = ui.picker.get() == Some(Picker::Model) && ui.models.with(|m| m.len()) > model_menu::SEARCH_ABOVE;
        let s = s
            .margin_horiz(8.0)
            .margin_top(4.0)
            .margin_bottom(2.0)
            .height(look::H_MD)
            .padding_horiz(6.0)
            .border(1.0)
            .border_radius(look::R_SM)
            .border_color(c.input_border)
            .background(c.input_bg)
            .color(c.input_fg)
            .cursor_color(floem::peniko::Brush::Solid(c.cursor))
            .apply_if(!on, |s| s.hide());
        crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
    });
    let search_id = search.id();
    // Typing lights the first row found.
    create_effect(move |_| {
        let _ = me.query.get();
        floem::reactive::untrack(|| {
            if ui.picker.get_untracked() == Some(Picker::Model) {
                let all = options(ui, Picker::Model);
                ui.picker_at.set(stepped(&all, all.len().saturating_sub(1), 1).unwrap_or(0));
            }
        });
    });
    // The note under the rows while a turn runs: when what is chosen now applies (the mode's from the next call, the
    // rest's at the turn's end).
    let foot = label(
        move || {
            if ui.picker.get() == Some(Picker::Mode) { NEXT_CALL.to_string() } else { NEXT_TURN.to_string() }
        },
    )
    .style(move |s| {
        let c = t.get();
        s.padding_horiz(10.0)
            .padding_vert(5.0)
            .font_size(12.0)
            .color(c.desc)
            .border_top(1.0)
            .border_color(c.menu_separator)
            .apply_if(!ui.running.get(), |s| s.hide())
    });
    let behind = empty().on_event_stop(EventListener::PointerDown, move |_| close()).style(|s| s.size_full());
    // The keys, for the menu and for its search field (which takes the keys of its own, so they are given to it too).
    let keys = Keys {
        down: Rc::new(move || step(1)),
        up: Rc::new(move || step(-1)),
        escape: Rc::new(move || {
            // The other models' menu closes first, then this one.
            if me.more.get_untracked() { me.more.set(false) } else { close() }
        }),
        right: Rc::new(move || {
            if ui.picker.get_untracked() == Some(Picker::Model)
                && !me.more.get_untracked()
                && let Some(o) = options(ui, Picker::Model).get(ui.picker_at.get_untracked())
                && o.kind == Kind::More
            {
                me.more_at.set(0);
                me.more.set(true);
            }
        }),
        left: Rc::new(move || me.more.set(false)),
        enter: Rc::new(move || {
            let Some(which) = ui.picker.get_untracked() else { return };
            let (all, at) = if which == Picker::Model && me.more.get_untracked() {
                (more_options(ui), me.more_at)
            } else {
                (options(ui, which), ui.picker_at)
            };
            if let Some(o) = all.get(at.get_untracked()) {
                pick(which, o.clone());
            }
        }),
    };
    let search = with_keys(search, &keys);
    let list = with_keys(
        v_stack((search, scroll(items).style(|s| s.min_height(0.0).flex_shrink(1.0_f32)), foot)).keyboard_navigable(),
        &keys,
    )
    .on_event_cont(EventListener::FocusLost, move |_| close())
    .style(move |s| {
        let c = t.get();
        let (pill, view) = (anchor.get(), frame.layout_rect());
        let (left, width) = place();
        let s = s
            .position(Position::Absolute)
            .inset_left(left)
            .inset_bottom(view.y1 - pill.y0 + 4.0)
            .width(width)
            .max_height((pill.y0 - view.y0 - 12.0).clamp(60.0, 360.0))
            .border(1.0)
            .border_color(c.menu_border)
            .border_radius(look::R_LG)
            .background(c.menu_bg)
            .font_size(look::TEXT)
            .selectable(false);
        look::lift(s, &c, Lift::Menu)
    });
    let id = list.id();
    create_effect(move |_| {
        if ui.picker.get().is_some() {
            if ui.picker.get() == Some(Picker::Model) && ui.models.with(|m| m.len()) > model_menu::SEARCH_ABOVE {
                search_id.request_focus();
            } else {
                id.request_focus();
            }
        }
    });
    // The other models' menu: beside the first (at its left when there is no room at its right, over it when the
    // pane is too narrow for both), its last row level with the first menu's.
    let beside = scroll(more_items).style(move |s| {
        let c = t.get();
        let (pill, view) = (anchor.get(), frame.layout_rect());
        let (left, width) = place();
        let (x, wide) = fly_at(left, width, view.width());
        let s = s
            .position(Position::Absolute)
            .inset_left(x)
            .inset_bottom(view.y1 - pill.y0 + 4.0)
            .width(wide)
            .max_height((pill.y0 - view.y0 - 12.0).clamp(60.0, 360.0))
            .border(1.0)
            .border_color(c.menu_border)
            .border_radius(look::R_LG)
            .background(c.menu_bg)
            .font_size(look::TEXT)
            .selectable(false)
            .apply_if(!(ui.picker.get() == Some(Picker::Model) && me.more.get()), |s| s.hide());
        look::lift(s, &c, Lift::Menu)
    });
    stack((behind, list, beside)).style(move |s| {
        s.position(Position::Absolute).inset(0.0).z_index(100).apply_if(ui.picker.get().is_none(), |s| s.hide())
    })
}

/// What the keys of an open menu do.
struct Keys {
    up: Rc<dyn Fn()>,
    down: Rc<dyn Fn()>,
    left: Rc<dyn Fn()>,
    right: Rc<dyn Fn()>,
    enter: Rc<dyn Fn()>,
    escape: Rc<dyn Fn()>,
}

/// A view that takes the menu's keys.
fn with_keys<V: View + 'static>(view: V, keys: &Keys) -> V {
    let k = |f: &Rc<dyn Fn()>| {
        let f = f.clone();
        move |_: &floem::event::Event| f()
    };
    view.on_key_down(Key::Named(NamedKey::Escape), |_| true, k(&keys.escape))
        .on_key_down(Key::Named(NamedKey::ArrowDown), |_| true, k(&keys.down))
        .on_key_down(Key::Named(NamedKey::ArrowUp), |_| true, k(&keys.up))
        .on_key_down(Key::Named(NamedKey::ArrowRight), |_| true, k(&keys.right))
        .on_key_down(Key::Named(NamedKey::ArrowLeft), |_| true, k(&keys.left))
        .on_key_down(Key::Named(NamedKey::Enter), |_| true, k(&keys.enter))
}

/// Where the other models' menu stands, and how wide it is, from the view's left: beside the first menu (which stands
/// at `left`, `width` across) at its right; at its left when there is no room at the right; over it when there is
/// room at neither.
fn fly_at(left: f64, width: f64, view: f64) -> (f64, f64) {
    let wide = MENU_MORE.min(view - 2.0 * look::GAP_LG).max(MENU_LEAST);
    let right = left + width - 2.0;
    if right + wide <= view - look::GAP_LG {
        (right, wide)
    } else if left - wide + 2.0 >= look::GAP_LG {
        (left - wide + 2.0, wide)
    } else {
        ((view - wide) / 2.0, wide)
    }
}

/// Where a menu that wants to be `want` across stands in a view `view` across, from the view's left, and how wide it
/// is: its left at the pill's, moved left as far as it must, within the composer's own margins.
fn placed(pill: f64, view: f64, want: f64) -> (f64, f64) {
    let wide = want.min(view - 2.0 * look::GAP_LG).max(MENU_LEAST);
    (pill.min(view - wide - look::GAP_LG).max(look::GAP_LG), wide)
}

/// The row the arrows go to from `at`, over the rows that cannot be chosen (none when none can).
fn stepped(all: &[Opt], at: usize, by: isize) -> Option<usize> {
    let n = all.len() as isize;
    (1..=n).map(|k| (at as isize + by * k).rem_euclid(n) as usize).find(|&i| all[i].enabled)
}

/// The session's messages that are this part's, taken in: what the pickers offer (`state`), and what is in force
/// (`status`, `refused`), which ends the wait for a choice made while a turn ran. Never taken away (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let me = ui.state::<Pickers>();
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let infos: Vec<ModelRow> =
                m["model_info"].as_array().into_iter().flatten().filter_map(ModelRow::from_json).collect();
            let levels: Vec<String> = m["thinking_levels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l.as_str().map(str::to_string))
                .collect();
            let modes: Vec<(String, String)> = m["modes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    Some((v["name"].as_str()?.to_string(), v["description"].as_str().unwrap_or("").to_string()))
                })
                .collect();
            set_if_new(me.infos, infos);
            set_if_new(me.levels, levels);
            set_if_new(me.modes, modes);
            set_if_new(me.team, m["team"] == true);
            // Said again while a turn runs (a face that asked for it), the choices made meanwhile still wait.
            let left = if m["running"] == true { me.pending.with_untracked(|p| settled(p, m)) } else { Vec::new() };
            set_if_new(me.pending, left);
        }
        // Arena's settings moved: its models as they are now (`banners.rs` takes the list).
        "settings_changed" => {
            let infos: Vec<ModelRow> =
                m["model_info"].as_array().into_iter().flatten().filter_map(ModelRow::from_json).collect();
            set_if_new(me.infos, infos);
        }
        "status" => {
            let mut left = me.pending.with_untracked(|p| settled(p, m));
            if of_the_next_turn(ui, m) {
                // Chosen on another face: shown here too.
                for (which, key, now) in
                    [(Picker::Model, "model", ui.model), (Picker::Thinking, "thinking", ui.thinking)]
                {
                    if let Some(v) = m[key].as_str().filter(|v| now.with_untracked(|n| n != v)) {
                        left.retain(|(w, _)| *w != which);
                        left.push((which, v.to_string()));
                    }
                }
            }
            set_if_new(me.pending, left);
            if let Some(on) = m["team"].as_bool() {
                set_if_new(me.team, on);
            }
        }
        "refused" => {
            if let Some(which) = m["of"].as_str().and_then(picker_of) {
                me.pending.update(|p| p.retain(|(w, _)| *w != which));
            }
        }
        _ => {}
    }
    false
}

/// Sets a signal only when the value is another.
fn set_if_new<T: PartialEq + 'static>(signal: RwSignal<T>, value: T) {
    if signal.with_untracked(|v| *v != value) {
        signal.set(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menus_names_begin_with_a_capital() {
        assert_eq!(capital("auto-edit"), "Auto-edit");
        assert_eq!(capital("xhigh"), "Xhigh");
        assert_eq!(capital(""), "");
    }

    #[test]
    fn a_menu_stays_within_the_composers_margins_and_the_modes_words_have_room() {
        // Room on the right: its left at the pill's.
        assert_eq!(placed(20.0, 380.0, MENU_LONG), (20.0, MENU_LONG));
        // A pill near the view's right: the menu ends where the composer does.
        assert_eq!(placed(160.0, 380.0, MENU_LONG), (68.0, MENU_LONG));
        // A narrow view: as wide as the composer, so its words wrap.
        assert_eq!(placed(160.0, 260.0, MENU_LONG), (12.0, 236.0));
        // A view narrower than the least menu: the least width.
        assert_eq!(placed(20.0, 100.0, MENU_LONG).1, MENU_LEAST);
    }

    #[test]
    fn a_models_line_is_what_the_session_says_of_it_or_why_it_cannot_be_chosen() {
        let m =
            ModelRow::from_json(&json!({"id": "qwen", "description": "  Fast and cheap\nsecond line", "vision": true}))
                .expect("a row");
        assert_eq!(m.note(), "Fast and cheap", "the first line, trimmed");
        assert!(m.can_choose());
        let cold = ModelRow::from_json(&json!({"id": "big", "tools": false, "thinking": false, "loaded": false}))
            .expect("a row");
        assert_eq!((cold.note().as_str(), cold.can_choose()), ("Not loaded now", false));
        let lazy = ModelRow { on_request: true, ..cold.clone() };
        assert_eq!((lazy.note().as_str(), lazy.can_choose()), ("Loads when asked", true));
        let plain = ModelRow::from_json(&json!({"id": "x", "context": 131072, "max_output": 4096})).expect("a row");
        assert_eq!(plain.note(), "", "what the window holds is not said under a name");
        let learned = |v: Value| ModelRow::from_json(&v).expect("a model").note();
        assert_eq!(learned(json!({"id": "a", "vision": true, "vision_learned": true})), "Sees images");
        let blind = json!({"id": "a", "description": "Fast", "vision_learned": false});
        assert_eq!(learned(blind), "Fast \u{b7} Cannot see images");
        assert!(ModelRow::from_json(&json!({"context": 1})).is_none(), "a row has an id");
    }

    #[test]
    fn a_model_the_session_does_not_describe_has_no_line_and_may_be_chosen() {
        let ui = Ui::new();
        ui.state::<Pickers>().infos.set(vec![ModelRow {
            id: "cold".into(),
            loaded: Some(false),
            ..Default::default()
        }]);
        ui.models.set(vec!["cold".into(), "other".into()]);
        ui.model.set("other".into());
        let rows = options(ui, Picker::Model);
        let said: Vec<(&str, bool, &str)> =
            rows[..2].iter().map(|o| (o.name.as_str(), o.enabled, o.detail.as_str())).collect();
        assert_eq!(said, [("other", true, ""), ("cold", false, "Not loaded now")]);
    }

    #[test]
    fn a_message_sent_now_is_read_by_the_model_it_goes_to() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let state = |running: bool, way: &str| {
            json!({"type": "state", "model": "sees", "mode": "ask", "thinking": "default", "while_working": way,
                "model_info": [{"id": "sees", "vision": true}, {"id": "blind", "vision": false}], "running": running})
        };
        ui.take(&state(true, "queue"), &send);
        choose(ui, &send, Picker::Model, "blind");
        assert_eq!(next_reader(ui), "blind", "a queued message begins a turn of the next model");
        assert!(sight(ui, &next_reader(ui)).is_some());
        ui.take(&state(true, "steer"), &send);
        assert_eq!(next_reader(ui), "sees", "one that joins the turn is read by the model that answers");
        ui.take(&json!({"type": "step_end", "context": {"used": 1, "size": 9, "model": "sees"}}), &send);
        ui.take(&json!({"type": "status", "model": "blind", "mode": "plan", "running": true}), &send);
        assert_eq!(next_reader(ui), "sees", "though the next model is said by now");
        assert_eq!(ui.model.get_untracked(), "sees", "whose window is still shown");
        assert_eq!(current(ui, Picker::Model), "blind", "the pick shows what was chosen, here or on another face");
        // The turn is over and the other model in force: pictures attached before are said not to be seen.
        ui.take(&json!({"type": "status", "model": "blind", "mode": "ask", "running": false}), &send);
        assert_eq!(next_reader(ui), "blind");
        ui.take(&json!({"type": "status", "model": "sees", "mode": "ask", "running": false}), &send);
        assert!(sight(ui, &next_reader(ui)).is_none());
    }

    #[test]
    fn a_choice_made_during_a_turn_is_shown_until_the_session_takes_it() {
        let ui = Ui::new();
        let sent = Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            Rc::new(move |m| sent.borrow_mut().push(m))
        };
        ui.take(
            &json!({"type": "state", "model": "big", "mode": "ask", "thinking": "default", "models": ["big", "small"],
                    "model_info": [{"id": "small", "thinking": false}], "running": true}),
            &send,
        );
        assert!(ui.running.get_untracked());
        assert_eq!(current(ui, Picker::Thinking), "default");
        sent.borrow_mut().clear();
        choose(ui, &send, Picker::Mode, "plan");
        choose(ui, &send, Picker::Model, "small");
        assert_eq!(sent.borrow().len(), 2, "both told at once: the mode taken now, the model at the turn's end");
        assert_eq!(
            ui.state::<Pickers>().pending.get_untracked(),
            [(Picker::Model, "small".to_string())],
            "the mode waits for nothing"
        );
        assert_eq!(current(ui, Picker::Model), "small");
        assert!(!ui.state::<Pickers>().infos.with_untracked(|i| thinks(i, &current(ui, Picker::Model))));
        // The session says the mode at once, as the turn's own: the pill shows it, and the turn still runs.
        ui.take(
            &json!({"type": "status", "model": "big", "mode": "plan", "thinking": "default", "running": true}),
            &send,
        );
        assert_eq!(current(ui, Picker::Mode), "plan");
        assert!(ui.running.get_untracked());
        // The state said again during the turn keeps the model that waits; the status at its end, with what was
        // before, too.
        ui.take(
            &json!({"type": "state", "model": "big", "mode": "plan", "models": ["big", "small"], "running": true}),
            &send,
        );
        ui.take(&json!({"type": "status", "model": "big", "mode": "plan", "thinking": "default"}), &send);
        assert_eq!(current(ui, Picker::Mode), "plan");
        assert_eq!(ui.state::<Pickers>().pending.get_untracked(), [(Picker::Model, "small".to_string())]);
        ui.take(&json!({"type": "refused", "of": "model"}), &send);
        assert!(ui.state::<Pickers>().pending.get_untracked().is_empty());
        assert_eq!(current(ui, Picker::Model), "big");
        // Between turns a choice is the session's at once: nothing waits.
        ui.take(&json!({"type": "status", "model": "big", "mode": "plan", "running": false}), &send);
        choose(ui, &send, Picker::Thinking, "high");
        assert!(ui.state::<Pickers>().pending.get_untracked().is_empty());
    }

    #[test]
    fn the_thinking_pick_is_there_only_while_the_model_thinks() {
        let infos = [
            ModelRow { id: "deep".into(), thinking: true, ..Default::default() },
            ModelRow { id: "quick".into(), thinking: false, ..Default::default() },
        ];
        assert!(thinks(&infos, "deep"));
        assert!(!thinks(&infos, "quick"));
        assert!(thinks(&infos, "unknown"), "a model not described may think");
    }

    #[test]
    fn the_models_button_is_its_name_whole_and_the_level_is_chosen_in_its_menu() {
        assert_eq!(model_menu::button_words("qwen"), "qwen");
        assert_eq!(model_menu::button_words(""), "Model");
        let arena = ModelRow::from_json(&json!({"id": "qwen", "levels": [{"level": "xhigh", "label": "Deep think"}],
            "default_thinking": "xhigh"}))
        .expect("a row");
        assert_eq!(arena.level_name("xhigh"), "Deep think");
        assert_eq!(arena.level_name("high"), "High", "a level it has no name for");
    }

    #[test]
    fn the_arrows_pass_over_the_divider_and_the_heading_and_the_quick_pick_lists_models_only() {
        let ui = Ui::new();
        let me = ui.state::<Pickers>();
        me.infos.set(vec![
            ModelRow::from_json(&json!({"id": "qwen", "levels": [{"level": "xhigh", "label": "Deep think"},
                {"level": "off", "label": "No thinking"}], "default_thinking": "xhigh"}))
            .expect("a row"),
            ModelRow { id: "small".into(), thinking: false, ..Default::default() },
        ]);
        ui.models.set(vec!["qwen".into(), "small".into()]);
        ui.model.set("qwen".into());
        ui.thinking.set("off".into());
        let rows = options(ui, Picker::Model);
        assert_eq!(rows[4].detail, "Arena's default: Deep think");
        let quick: Vec<String> = quick_rows(ui, Picker::Model).into_iter().map(|o| o.value).collect();
        assert_eq!(quick, ["qwen", "small"], "the quick pick has the models alone");
        // From the last model the arrows go to Default, over the divider and the heading.
        assert_eq!(stepped(&rows, 1, 1), Some(4));
        assert_eq!(stepped(&rows, 4, -1), Some(1));
        // A model that offers no level: Default alone, and no section for it.
        me.infos.set(vec![ModelRow::from_json(&json!({"id": "deepseek:chat", "levels": []})).expect("a row")]);
        ui.model.set("deepseek:chat".into());
        ui.thinking.set("default".into());
        assert_eq!(options(ui, Picker::Model).len(), 3, "the two models and the one in force");
        assert_eq!(options(ui, Picker::Thinking).iter().map(|o| o.value.as_str()).collect::<Vec<_>>(), ["default"]);
    }

    #[test]
    fn the_other_models_menu_stands_beside_the_first_or_over_it_in_a_narrow_pane() {
        // Room at the right: beside it.
        assert_eq!(fly_at(20.0, 300.0, 700.0), (318.0, MENU_MORE));
        // No room at the right: at its left.
        assert_eq!(fly_at(300.0, 300.0, 620.0), (42.0, MENU_MORE));
        // A narrow pane: over it, inside the pane.
        let (x, w) = fly_at(12.0, 300.0, 340.0);
        assert!(x >= 12.0 && x + w <= 340.0 - 12.0 + 0.001, "{x} {w}");
    }

    #[test]
    fn a_choice_made_in_the_model_menu_is_the_one_used_last_and_stands_first() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let names: Vec<String> = (1..=8).map(|n| format!("m{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        menu_of(ui, &refs, "m1", names.iter().map(|n| plain(n)).collect());
        choose(ui, &send, Picker::Model, "m7");
        ui.model.set("m7".into());
        assert_eq!(menu_shape(ui)[..3], ["\u{2713} m7", "m1", "m2"]);
        let quick: Vec<String> = quick_rows(ui, Picker::Model).into_iter().map(|o| o.value).collect();
        assert_eq!(quick, ["m7", "m1", "m2", "m3", "m4", "m5", "m6", "m8"]);
    }

    /// The model menu's rows as a person reads them: a check before the one in force, "---" for a divider, "#" for a
    /// heading, "> " for the row that opens the other models, and the words of an empty menu.
    fn menu_shape(ui: Ui) -> Vec<String> {
        options(ui, Picker::Model)
            .iter()
            .map(|o| match o.kind {
                Kind::Line => "---".to_string(),
                Kind::Heading => format!("#{}", o.name),
                Kind::Muted | Kind::More => o.name.clone(),
                Kind::Choice => {
                    let on = o.enabled && current(ui, o.of.unwrap_or(Picker::Model)) == o.value;
                    format!("{}{}", if on { "\u{2713} " } else { "" }, o.name)
                }
            })
            .collect()
    }

    fn more_shape(ui: Ui) -> Vec<String> {
        more_options(ui).iter().map(|o| o.name.clone()).collect()
    }

    fn menu_of(ui: Ui, models: &[&str], now: &str, infos: Vec<ModelRow>) {
        ui.models.set(models.iter().map(|m| m.to_string()).collect());
        ui.model.set(now.to_string());
        ui.thinking.set("default".into());
        ui.state::<Pickers>().infos.set(infos);
        ui.state::<Pickers>().recent.set(Vec::new());
    }

    fn plain(id: &str) -> ModelRow {
        ModelRow { id: id.into(), thinking: false, ..Default::default() }
    }

    #[test]
    fn the_model_menu_of_three_models_lists_them_and_nothing_else() {
        let ui = Ui::new();
        menu_of(ui, &["a", "b", "c"], "a", vec![plain("a"), plain("b"), plain("c")]);
        assert_eq!(menu_shape(ui), ["\u{2713} a", "b", "c"]);
    }

    #[test]
    fn the_model_menu_of_eight_models_lists_five_and_opens_the_rest_under_more_models() {
        let ui = Ui::new();
        let names: Vec<String> = (1..=8).map(|n| format!("m{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        menu_of(ui, &refs, "m1", names.iter().map(|n| plain(n)).collect());
        assert_eq!(menu_shape(ui), ["\u{2713} m1", "m2", "m3", "m4", "m5", "---", "More models"]);
        assert_eq!(more_shape(ui), ["m6", "m7", "m8"]);
    }

    #[test]
    fn a_model_that_does_not_think_has_no_thinking_section() {
        let ui = Ui::new();
        menu_of(
            ui,
            &["qwen", "small"],
            "small",
            vec![ModelRow::from_json(&json!({"id": "qwen"})).expect("a row"), plain("small")],
        );
        assert_eq!(menu_shape(ui), ["\u{2713} small", "qwen"]);
    }

    #[test]
    fn a_model_with_levels_has_one_thinking_section_under_a_divider() {
        let ui = Ui::new();
        let qwen = ModelRow::from_json(&json!({"id": "qwen", "levels": [{"level": "xhigh", "label": "Deep think"},
            {"level": "off", "label": "No thinking"}], "default_thinking": "xhigh"}))
        .expect("a row");
        menu_of(ui, &["qwen", "small"], "qwen", vec![qwen, plain("small")]);
        ui.thinking.set("off".into());
        assert_eq!(
            menu_shape(ui),
            ["\u{2713} qwen", "small", "---", "#Thinking", "Default", "Deep think", "\u{2713} No thinking"]
        );
    }

    #[test]
    fn an_empty_model_list_says_so_in_one_muted_row() {
        let ui = Ui::new();
        menu_of(ui, &[], "", Vec::new());
        assert_eq!(menu_shape(ui), ["No models"]);
        assert!(!options(ui, Picker::Model)[0].enabled);
    }

    #[test]
    fn a_very_long_model_name_is_cut_with_an_ellipsis_and_kept_whole_for_the_tooltip() {
        let ui = Ui::new();
        let long = "provider-with-a-long-name:an-even-longer-model-name-v2-instruct-2026-12-01";
        menu_of(ui, &["short", long], "short", vec![plain("short"), plain(long)]);
        let rows = options(ui, Picker::Model);
        assert!(rows[1].name.ends_with('\u{2026}') && rows[1].name.chars().count() < long.chars().count());
        assert_eq!(rows[1].tip, long);
        assert_eq!(rows[1].value, long, "what is chosen is the whole name");
        assert_eq!(rows[0].tip, "", "a name that fits needs no tooltip");
    }

    #[test]
    fn team_mode_is_turned_on_and_off_in_the_tools_menu() {
        let ui = Ui::new();
        let sent = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = sent.clone();
        let send: Send = Rc::new(move |m| to.borrow_mut().push(m));
        let rows = team_rows(ui, &send);
        assert_eq!(popup::said(&rows), ["Team Mode (many more tokens)"]);
        ui.take(&json!({"type": "status", "model": "m", "mode": "ask", "team": true}), &send);
        let rows = team_rows(ui, &send);
        assert_eq!(popup::said(&rows), ["✓ Team Mode (many more tokens)"]);
        let popup::Item::Entry(e) = &rows[0] else { panic!("an entry") };
        (e.run.as_ref().expect("runs"))();
        assert_eq!(*sent.borrow(), [json!({"type": "team", "on": false})]);
    }

    #[test]
    fn a_choice_made_during_a_turn_waits_until_the_session_has_it() {
        let pending = vec![(Picker::Mode, "plan".to_string()), (Picker::Model, "small".to_string())];
        // At the turn's end the session first says what it had.
        let old = json!({"type": "status", "mode": "ask", "model": "big", "thinking": "default"});
        assert_eq!(settled(&pending, &old), pending);
        // Then it takes the mode that waited.
        let mode = json!({"type": "status", "mode": "plan", "model": "big", "thinking": "default"});
        assert_eq!(settled(&pending, &mode), [(Picker::Model, "small".to_string())]);
        let both = json!({"type": "status", "mode": "plan", "model": "small", "thinking": "default"});
        assert!(settled(&pending, &both).is_empty());
        assert_eq!(pending_of(&pending, Picker::Model).as_deref(), Some("small"));
        assert_eq!(pending_of(&pending, Picker::Thinking), None);
        assert_eq!((picker_of("thinking"), picker_of("send")), (Some(Picker::Thinking), None));
    }

    #[test]
    fn the_arrows_pass_over_what_cannot_be_chosen() {
        let o = |enabled| Opt {
            value: String::new(),
            name: String::new(),
            detail: String::new(),
            enabled,
            of: None,
            kind: Kind::Choice,
            tip: String::new(),
        };
        let all = [o(true), o(false), o(true)];
        assert_eq!(stepped(&all, 0, 1), Some(2));
        assert_eq!(stepped(&all, 2, 1), Some(0));
        assert_eq!(stepped(&all, 0, -1), Some(2));
        assert_eq!(stepped(&[o(false)], 0, 1), None);
        assert_eq!(stepped(&[], 0, 1), None);
    }

    #[test]
    fn the_modes_that_let_more_run_are_drawn_apart() {
        assert_eq!(tone(Picker::Mode, "yolo"), Tone::Danger);
        assert_eq!(tone(Picker::Mode, "plan"), Tone::Accent);
        assert_eq!(tone(Picker::Mode, "ask"), Tone::Plain);
        assert_eq!(tone(Picker::Model, "yolo"), Tone::Plain);
    }
}
