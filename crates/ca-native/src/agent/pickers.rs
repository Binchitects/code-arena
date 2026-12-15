//! The input's pickers, as VS Code's chat input has them: the mode, the model and how much it thinks, each a pill
//! opening a menu over itself.
//!
//! What they offer is the session's (`state`: `models` and `model_info`, `thinking_levels`, `modes`), with the
//! window's own lists when a session says none. A model's row says what the gateway knows of it (its window, its
//! longest answer, whether it calls tools, thinks, sees images); one that is not loaded and does not load when
//! asked cannot be chosen. How much it thinks is chosen under the models in the model's menu, and in the toolbar's
//! "+" menu (its Thinking submenu): the levels the model offers (its row's `levels`, by their names), Default first;
//! none while the model does not think. The model's pill says the level beside its name (`qwen · Balanced`), and
//! "Team" while team mode is on; the "+" menu turns team mode on and off.
//!
//! The pickers work while a turn runs. The mode is the session's at once, from the turn's next call (its `status`
//! says so while the turn runs); the model and the thinking are taken when the turn ends (`deferred`), so until the
//! session's `status` says them the pill shows what was chosen and the menu says it applies to the next turn.

use std::rc::Rc;

use floem::event::EventListener;
use floem::keyboard::{Key, NamedKey};
use floem::kurbo::Rect;
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect};
use floem::style::{CursorStyle, Position, TextOverflow};
use floem::views::{Decorators, container, dyn_stack, empty, h_stack, label, scroll, stack, v_stack};
use floem::{IntoView, View, ViewId};
use serde_json::{Value, json};

use super::slots;
use crate::icons::icon;
use crate::state::{Picker, Send, Ui};
use crate::widgets::look::{self, Lift};
use crate::widgets::{popup, pressable, toast};

/// A menu's width: the least, the thinking's, and the mode's and the model's, whose rows say more of each choice.
const MENU_LEAST: f64 = 160.0;
const MENU_SHORT: f64 = 180.0;
const MENU_LONG: f64 = 300.0;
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

/// The value of a row that is a heading only (never a level or a model).
const HEADING: &str = "\u{0}heading";

/// What the menus say while a turn runs: of the model and the thinking, and of the mode.
const NEXT_TURN: &str = "Applies to the next turn";
const NEXT_CALL: &str = "Applies from the agent's next call";
/// What the model menu says when there is no model.
const NO_MODEL: &str = "The gateway lists no model.";
/// What choosing Yolo warns of.
const YOLO_WARNING: &str = "Yolo mode: edits and commands now run without asking. Choose Ask to be asked again.";

/// A model as the session describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelRow {
    pub id: String,
    /// Its window and its longest answer, in tokens.
    pub context: Option<u64>,
    pub max_output: Option<u64>,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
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
            context: v["context"].as_u64(),
            max_output: v["max_output"].as_u64(),
            tools: flag("tools", true),
            thinking: flag("thinking", true),
            vision: flag("vision", false),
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

    /// What its row says of it, as the old Code Arena's badges.
    fn badges(&self) -> String {
        let mut said = Vec::new();
        match self.loaded {
            Some(false) if self.on_request => said.push("Loads when asked".to_string()),
            Some(false) => said.push("Not loaded now".to_string()),
            _ => {}
        }
        if let Some(c) = self.context {
            said.push(format!("{} context", tokens(c)));
        }
        if let Some(o) = self.max_output {
            said.push(format!("answers up to {}", tokens(o)));
        }
        for (has, word) in [(self.tools, "Tools"), (self.thinking, "Thinks"), (self.vision, "Sees images")] {
            if has {
                said.push(word.to_string());
            }
        }
        said.join(" · ")
    }
}

/// A count of tokens as a menu says it: 128K, 200K, 1M.
fn tokens(n: u64) -> String {
    const K: u64 = 1024;
    let short = |n: u64, by: u64, unit: &str| {
        let tenths = (n * 10 + by / 2) / by;
        if tenths.is_multiple_of(10) {
            format!("{}{unit}", tenths / 10)
        } else {
            format!("{}.{}{unit}", tenths / 10, tenths % 10)
        }
    };
    match n {
        n if n >= K * K && n.is_multiple_of(K * K) => format!("{}M", n / (K * K)),
        n if n >= 1_000_000 => short(n, 1_000_000, "M"),
        n if n >= K && n.is_multiple_of(K) => format!("{}K", n / K),
        n if n >= 1000 => short(n, 1000, "K"),
        n => n.to_string(),
    }
}

/// The pickers' own state: what the session offers, and what was chosen while a turn ran.
#[derive(Clone, Copy)]
pub struct Pickers {
    infos: RwSignal<Vec<ModelRow>>,
    levels: RwSignal<Vec<String>>,
    modes: RwSignal<Vec<(String, String)>>,
    /// Chosen while a turn ran, not yet in force: the session takes it when the turn ends.
    pending: RwSignal<Vec<(Picker, String)>>,
    /// The first of the pills on screen: where Tab goes from the box when the toolbar has no "+".
    first: RwSignal<Option<ViewId>>,
    /// Team mode is on, as the session last said.
    team: RwSignal<bool>,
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
        }
    }
}

/// Gives the keys to the pills: Tab from a box with no "+" goes to the first of them, and on from there as Tab does.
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

/// What a picker has in force, or what was chosen for it while a turn ran.
/// Whether the session said the model sees pictures (one it did not describe does not, as the driver has it).
pub fn sees(ui: Ui, model: &str) -> bool {
    ui.state::<Pickers>().infos.with(|i| i.iter().any(|m| m.id == model && m.vision))
}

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
                ("default", None) => "The model's own".to_string(),
                _ => String::new(),
            };
            Opt {
                value: l.clone(),
                name: row.map(|r| r.level_name(l)).unwrap_or_else(|| capital(l)),
                detail,
                enabled: true,
                of: Some(Picker::Thinking),
            }
        })
        .collect()
}

/// The level in force as the model's pill says it beside the model: its name for the model ("Balanced"); Default by
/// the level it sends when the session says one. None while the model does not think.
fn level_shown(row: Option<&ModelRow>, now: &str) -> Option<String> {
    if row.is_some_and(|r| !r.thinking) {
        return None;
    }
    let level =
        if now.is_empty() || now == "default" { row.and_then(|r| r.default_thinking.as_deref()) } else { Some(now) };
    Some(match (level, row) {
        (Some(l), Some(r)) => r.level_name(l),
        (Some(l), None) => capital(l),
        (None, _) => "Default".to_string(),
    })
}

/// The model's pill: its id, the level beside it, and "Team" while team mode is on.
fn model_pill(model: &str, level: Option<String>, team: bool) -> String {
    let mut words = vec![model.to_string()];
    words.extend(level);
    if team {
        words.push("Team".into());
    }
    words.join(" · ")
}

/// What turning team mode on tells: what it does, and what it costs.
const TEAM_ON: &str = "Team mode: for larger tasks the agent plans, splits the work among helpers and checks the result before it answers. Takes longer and uses many more tokens.";

/// The "+" menu's Team Mode: checked while it is on; turned on, it says what it costs.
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

/// The "+" menu's Thinking submenu: the levels, a dot by the one in force (or chosen and waiting); none while the
/// model does not think. Choosing one is choosing it in the pill.
fn thinking_rows(ui: Ui, send: &Send) -> Vec<popup::Item> {
    let me = ui.state::<Pickers>();
    let model = current(ui, Picker::Model);
    if !me.infos.with_untracked(|i| thinks(i, &model)) {
        return Vec::new();
    }
    let now = current(ui, Picker::Thinking);
    let offered = options(ui, Picker::Thinking);
    // Default alone (a model no level reaches): nothing to choose.
    if offered.len() < 2 {
        return Vec::new();
    }
    let levels = offered
        .into_iter()
        .map(|o| {
            let send = send.clone();
            let value = o.value.clone();
            // Nothing in force said yet is the model's own.
            let on = o.value == now || (now.is_empty() && o.value == "default");
            popup::entry(&o.name, move || {
                if value != current(ui, Picker::Thinking) {
                    choose(ui, &send, Picker::Thinking, &value);
                }
            })
            .radio(on)
            .into()
        })
        .collect();
    vec![popup::submenu("Thinking", levels).into()]
}

/// What it adds to the window's registries, once at start: the Thinking submenu of the toolbar's "+" menu, and Team
/// Mode.
pub fn register(_ui: Ui, _send: &Send) {
    slots::add_menu("thinking", 40, |ui, send, _| thinking_rows(ui, send));
    slots::add_menu("team", 41, |ui, send, _| team_rows(ui, send));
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
        Picker::Model => {
            let (mut all, now) = (ui.models.get_untracked(), current(ui, Picker::Model));
            if !now.is_empty() && !all.contains(&now) {
                all.insert(0, now.clone());
            }
            let infos = me.infos.get_untracked();
            let mut rows = model_options(&all, &infos);
            // Under the models, the levels of the one in force (none while it does not think).
            if thinks(&infos, &now) {
                let row = infos.iter().find(|m| m.id == now);
                let levels = level_options(row, &me.levels.get_untracked(), &current(ui, Picker::Thinking));
                if levels.len() > 1 {
                    rows.push(Opt {
                        value: HEADING.into(),
                        name: "Thinking".into(),
                        detail: String::new(),
                        enabled: false,
                        of: Some(Picker::Thinking),
                    });
                    rows.extend(levels);
                }
            }
            rows
        }
    }
}

/// The model menu's rows: each model with what the session says of it.
fn model_options(all: &[String], infos: &[ModelRow]) -> Vec<Opt> {
    all.iter()
        .map(|id| {
            let info = infos.iter().find(|m| &m.id == id);
            Opt {
                value: id.clone(),
                name: id.clone(),
                detail: info.map(ModelRow::badges).unwrap_or_default(),
                enabled: info.is_none_or(ModelRow::can_choose),
                of: None,
            }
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
    options(ui, which).into_iter().filter(|o| o.enabled && o.of.is_none()).collect()
}

/// A picker's choices as a quick pick (the status bar's mode and model open it): the one in force lit, what each
/// is said of dimmed beside it, and the ones that cannot be chosen left out. Taking one is choosing it in the pill.
pub fn quick(ui: Ui, send: &Send, which: Picker) {
    let (title, placeholder) = match which {
        Picker::Mode => ("Agent Mode", "Select how much runs without asking"),
        Picker::Model => ("Agent Model", "Select the agent's model"),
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

/// One of the input's pickers, as VS Code's chat input has them: what is in force and a chevron, opening its menu
/// over itself. They open while a turn runs too: the choice applies to the next turn. The thinking pill is there
/// only as `thinking_shown` says; the mode that lets everything run is red, the read-only one in the accent.
pub(super) fn pill(ui: Ui, which: Picker, anchor: RwSignal<Rect>) -> impl IntoView {
    let t = ui.colors;
    let me = ui.state::<Pickers>();
    let view = h_stack((
        label(move || {
            let now = current(ui, which);
            match which {
                Picker::Mode if now.is_empty() => "Agent".to_string(),
                Picker::Thinking if now.is_empty() => "Thinking".to_string(),
                Picker::Thinking => format!("Thinking: {}", capital(&now)),
                Picker::Model => {
                    let level =
                        me.infos.with(|i| level_shown(i.iter().find(|m| m.id == now), &current(ui, Picker::Thinking)));
                    model_pill(&now, level, me.team.get())
                }
                _ => named(which, &now),
            }
        })
        .style(|s| s.min_width(0.0).max_width(PILL_WORDS).text_ellipsis()),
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
        ui.picker_at.set(options(ui, which).iter().position(|o| o.value == now).unwrap_or(0));
        anchor.set(id.layout_rect());
        ui.picker.set(Some(which));
    })
    .style(move |s| {
        let c = t.get();
        let now = current(ui, which);
        // The level is said in the model's pill: the thinking's own is drawn only by a face that asks for it.
        let hidden = which == Picker::Thinking;
        let lit = ui.picker.get() == Some(which);
        let s = s
            .gap(2.0)
            .items_center()
            // The toolbar wraps before a pill gives way: only one wider than the whole row is cut.
            .min_width(0.0)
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

/// The open picker's menu, as VS Code's: 26 px items, a check by the one in force and what each is said of dimmed
/// beside it, in a layer over the whole view (so every item is within the view's bounds and takes the pointer),
/// placed over the pill that opened it, and a note under them while a turn runs. The menu takes the keys while it
/// is open (the arrows, Enter, Escape) and closes on a press anywhere else: in the view, on the layer; elsewhere in
/// the window, by losing the keys. `frame` is the view, whose place in the window is the layer's (a hidden layer
/// has none), and `back` the input, which the keys go back to.
pub(super) fn menu(ui: Ui, send: Send, anchor: RwSignal<Rect>, frame: ViewId, back: ViewId) -> impl IntoView {
    let t = ui.colors;
    let close = move || {
        ui.picker.set(None);
        back.request_focus();
    };
    let pick: Rc<dyn Fn(Picker, Opt)> = Rc::new(move |which, o| {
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
        let want = match ui.picker.get() {
            Some(Picker::Thinking) => MENU_SHORT,
            _ => MENU_LONG,
        };
        placed(pill.x0 - view.x0, view.width(), want)
    };
    let across = move || place().1;
    let items = {
        let pick = pick.clone();
        dyn_stack(
            move || {
                let which = ui.picker.get();
                let all = which.map(|w| options(ui, w)).unwrap_or_default();
                all.into_iter().enumerate().filter_map(|(n, o)| Some((n, which?, o))).collect::<Vec<_>>()
            },
            |item: &(usize, Picker, Opt)| item.clone(),
            move |(n, which, o): (usize, Picker, Opt)| {
                let (pick, value, enabled) = (pick.clone(), o.value.clone(), o.enabled);
                let (name, detail, tint) = (o.name.clone(), o.detail.clone(), tone(which, &o.value));
                // A level under the models is checked as the thinking in force is.
                let checks = o.of.unwrap_or(which);
                let no_detail = o.detail.is_empty();
                h_stack((
                    // The check's room is kept on every row, so the names stand level.
                    container(
                        icon("check", 16.0).style(move |s| s.apply_if(current(ui, checks) != value, |s| s.hide())),
                    )
                    .style(|s| s.width(16.0).height(16.0).flex_shrink(0.0_f32)),
                    v_stack((
                        label(move || name.clone()).style(move |s| {
                            let c = t.get();
                            let lit = ui.picker_at.get() == n && enabled;
                            s.apply_if(!lit, |s| s.color(tone_color(&c, tint, c.menu_fg)))
                        }),
                        // What a mode lets run is read whole before it is chosen: it wraps, never cut.
                        label(move || detail.clone()).style(move |s| {
                            let c = t.get();
                            let lit = ui.picker_at.get() == n && enabled;
                            s.width_full()
                                .min_width(0.0)
                                .font_size(look::TEXT_SM)
                                .line_height(1.35)
                                .text_overflow(TextOverflow::Wrap)
                                .apply_if(!lit, |s| s.color(c.desc))
                                .apply_if(no_detail, |s| s.hide())
                        }),
                    ))
                    .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).gap(1.0)),
                ))
                // On the press: a press takes the keys from the menu, and so would close it before a click.
                .on_event_stop(EventListener::PointerDown, move |_| pick(which, o.clone()))
                .on_event_cont(EventListener::PointerEnter, move |_| {
                    if enabled {
                        ui.picker_at.set(n)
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
                        s.cursor(CursorStyle::Pointer).apply_if(ui.picker_at.get() == n, |s| {
                            s.background(c.menu_selected).color(c.menu_selected_fg)
                        })
                    } else {
                        s.color(crate::widgets::mix(c.menu_fg, c.menu_bg, 0.6))
                    }
                })
            },
        )
        .style(move |s| s.flex_col().width(across() - 2.0).padding_vert(4.0))
    };
    let step = move |by: isize| {
        let all = ui.picker.get_untracked().map(|w| options(ui, w)).unwrap_or_default();
        let at = ui.picker_at.get_untracked();
        if let Some(next) = stepped(&all, at, by) {
            ui.picker_at.set(next);
        }
    };
    // The note under the rows: there is no model, or when what is chosen now applies (the mode's from the next call,
    // the rest's at the turn's end).
    let foot = label(move || {
        if ui.picker.get() == Some(Picker::Model) && ui.models.get().is_empty() {
            NO_MODEL.to_string()
        } else if ui.picker.get() == Some(Picker::Mode) {
            NEXT_CALL.to_string()
        } else {
            NEXT_TURN.to_string()
        }
    })
    .style(move |s| {
        let c = t.get();
        let none = ui.picker.get() == Some(Picker::Model) && ui.models.get().is_empty();
        s.padding_horiz(10.0)
            .padding_vert(5.0)
            .font_size(12.0)
            .color(c.desc)
            .border_top(1.0)
            .border_color(c.menu_separator)
            .apply_if(!none && !ui.running.get(), |s| s.hide())
    });
    let behind = empty().on_event_stop(EventListener::PointerDown, move |_| close()).style(|s| s.size_full());
    let list = v_stack((scroll(items).style(|s| s.min_height(0.0).flex_shrink(1.0_f32)), foot))
        .keyboard_navigable()
        .on_key_down(Key::Named(NamedKey::Escape), |_| true, move |_| close())
        .on_key_down(Key::Named(NamedKey::ArrowDown), |_| true, move |_| step(1))
        .on_key_down(Key::Named(NamedKey::ArrowUp), |_| true, move |_| step(-1))
        .on_key_down(
            Key::Named(NamedKey::Enter),
            |_| true,
            move |_| {
                if let Some(which) = ui.picker.get_untracked()
                    && let Some(o) = options(ui, which).get(ui.picker_at.get_untracked())
                {
                    pick(which, o.clone());
                }
            },
        )
        .on_event_cont(EventListener::FocusLost, move |_| ui.picker.set(None))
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
            id.request_focus();
        }
    });
    stack((behind, list)).style(move |s| {
        s.position(Position::Absolute).inset(0.0).z_index(100).apply_if(ui.picker.get().is_none(), |s| s.hide())
    })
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
            let left = me.pending.with_untracked(|p| settled(p, m));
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
    fn a_count_of_tokens_is_said_short() {
        assert_eq!(tokens(131072), "128K");
        assert_eq!(tokens(200000), "200K");
        assert_eq!(tokens(1048576), "1M");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(tokens(32768), "32K");
        assert_eq!(tokens(8192), "8K");
        assert_eq!(tokens(1500), "1.5K");
        assert_eq!(tokens(512), "512");
    }

    #[test]
    fn a_models_row_says_what_the_session_knows_of_it() {
        let m = ModelRow::from_json(&json!({"id": "qwen", "context": 131072, "max_output": 16384, "vision": true}))
            .expect("a row");
        assert_eq!(m.badges(), "128K context · answers up to 16K · Tools · Thinks · Sees images");
        assert!(m.can_choose());
        let cold = ModelRow::from_json(&json!({"id": "big", "tools": false, "thinking": false, "loaded": false}))
            .expect("a row");
        assert_eq!((cold.badges().as_str(), cold.can_choose()), ("Not loaded now", false));
        let lazy = ModelRow { on_request: true, ..cold.clone() };
        assert_eq!((lazy.badges().as_str(), lazy.can_choose()), ("Loads when asked", true));
        assert!(ModelRow::from_json(&json!({"context": 1})).is_none(), "a row has an id");
    }

    #[test]
    fn a_model_the_session_does_not_describe_has_no_badges_and_may_be_chosen() {
        let infos = [ModelRow { id: "cold".into(), loaded: Some(false), ..Default::default() }];
        let rows = model_options(&["cold".into(), "other".into()], &infos);
        assert_eq!((rows[0].enabled, rows[0].detail.as_str()), (false, "Not loaded now"));
        assert_eq!((rows[1].enabled, rows[1].detail.as_str()), (true, ""));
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
    fn the_model_pill_says_the_level_by_the_models_names_for_it_and_team_mode() {
        let arena = ModelRow::from_json(&json!({"id": "qwen", "levels": [{"level": "xhigh", "label": "Deep think"},
            {"level": "medium", "label": "Balanced"}, {"level": "off", "label": "No thinking"}],
            "default_thinking": "medium"}))
        .expect("a row");
        assert_eq!(level_shown(Some(&arena), "default").as_deref(), Some("Balanced"), "Default by what it sends");
        assert_eq!(level_shown(Some(&arena), "").as_deref(), Some("Balanced"));
        assert_eq!(level_shown(Some(&arena), "xhigh").as_deref(), Some("Deep think"));
        assert_eq!(level_shown(Some(&arena), "high").as_deref(), Some("High"), "a level it has no name for");
        let own = ModelRow::from_json(&json!({"id": "claude", "levels": [{"level": "low"}]})).expect("a row");
        assert_eq!(level_shown(Some(&own), "default").as_deref(), Some("Default"));
        let plain = ModelRow::from_json(&json!({"id": "small", "thinking": false})).expect("a row");
        assert_eq!(level_shown(Some(&plain), "high"), None, "a model that does not think says no level");
        assert_eq!(level_shown(None, "low").as_deref(), Some("Low"));
        assert_eq!(model_pill("qwen", Some("Balanced".into()), false), "qwen · Balanced");
        assert_eq!(model_pill("qwen", Some("Balanced".into()), true), "qwen · Balanced · Team");
        assert_eq!(model_pill("small", None, false), "small");
    }

    #[test]
    fn the_model_menu_lists_the_levels_of_the_model_in_force_under_the_models() {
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
        let said: Vec<(&str, bool, Option<Picker>)> = rows.iter().map(|o| (o.name.as_str(), o.enabled, o.of)).collect();
        assert_eq!(
            said,
            [
                ("qwen", true, None),
                ("small", true, None),
                ("Thinking", false, Some(Picker::Thinking)),
                ("Default", true, Some(Picker::Thinking)),
                ("Deep think", true, Some(Picker::Thinking)),
                ("No thinking", true, Some(Picker::Thinking)),
            ]
        );
        assert_eq!(rows[3].detail, "Arena's default: Deep think");
        // The status bar's quick pick of the model offers the models alone.
        let quick: Vec<String> = quick_rows(ui, Picker::Model).into_iter().map(|o| o.value).collect();
        assert_eq!(quick, ["qwen", "small"]);
        // The arrows pass over the heading.
        assert_eq!(stepped(&rows, 1, 1), Some(3));
        ui.model.set("small".into());
        assert_eq!(options(ui, Picker::Model).len(), 2, "no levels while the model does not think");
        // A model that offers no level: Default alone, and no heading for it.
        me.infos.set(vec![ModelRow::from_json(&json!({"id": "deepseek:chat", "levels": []})).expect("a row")]);
        ui.model.set("deepseek:chat".into());
        ui.thinking.set("default".into());
        assert_eq!(options(ui, Picker::Model).len(), 3, "the two models and the one in force");
        assert_eq!(options(ui, Picker::Thinking).iter().map(|o| o.value.as_str()).collect::<Vec<_>>(), ["default"]);
    }

    #[test]
    fn team_mode_is_turned_on_and_off_in_the_plus_menu() {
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
    fn the_plus_menu_chooses_the_thinking_from_the_levels_offered() {
        let ui = Ui::new();
        let sent = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = sent.clone();
        let send: Send = Rc::new(move |m| to.borrow_mut().push(m));
        let me = ui.state::<Pickers>();
        me.infos.set(vec![
            ModelRow { id: "deep".into(), thinking: true, ..Default::default() },
            ModelRow { id: "quick".into(), thinking: false, ..Default::default() },
        ]);
        me.levels.set(vec!["default".into(), "low".into(), "high".into()]);
        ui.model.set("deep".into());
        let rows = thinking_rows(ui, &send);
        assert_eq!(popup::said(&rows), ["Thinking > ✓ Default, Low, High"]);
        let popup::Item::Entry(e) = &rows[0] else { panic!("a submenu") };
        popup::choose(&e.sub, "High");
        assert_eq!(*sent.borrow(), [json!({"type": "thinking", "level": "high"})]);
        ui.thinking.set("high".into());
        assert_eq!(popup::said(&thinking_rows(ui, &send)), ["Thinking > Default, Low, ✓ High"]);
        // The one in force chosen again says nothing to the session.
        let rows = thinking_rows(ui, &send);
        let popup::Item::Entry(e) = &rows[0] else { panic!("a submenu") };
        popup::choose(&e.sub, "High");
        assert_eq!(sent.borrow().len(), 1);
        ui.model.set("quick".into());
        assert!(thinking_rows(ui, &send).is_empty(), "no submenu while the model does not think");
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
        let o = |enabled| Opt { value: String::new(), name: String::new(), detail: String::new(), enabled, of: None };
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
