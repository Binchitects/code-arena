//! An Arena project in an editor tab ("project:" and its id), as Arena's own page shows it: its numbers over a
//! time window with their export (Overview), its goals and tasks, what is in it (the session open now put in it or
//! taken out, its chats and sessions continued here), its people, and its settings for its owners.
//!
//! The driver reads Arena (`project_view`, `project_export`, `project_put_session` in `ide_arena.rs`); each reply
//! carries the project's id, and a page is taken only for the window its tab shows. The page is asked again when
//! the tab is shown, on Refresh, once the session is put in or taken out, and after each turn when the session's
//! chat counts to it (what the turn used is then in its numbers).

use std::collections::HashMap;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, Style, TextOverflow};
use floem::views::{
    Decorators, container, dyn_container, dyn_stack, empty, h_stack, h_stack_from_iter, label, scroll, v_stack,
    v_stack_from_iter,
};
use floem::{IntoView, View};
use serde_json::{Value, json};

use crate::assistants;
use crate::editor::kinds;
use crate::icons::icon;
use crate::state::{Send, Tab, Ui};
use crate::widgets::popup::{self, At};
use crate::widgets::tip::tooltip;
use crate::widgets::{Theme, action, bold, button, toast};

/// Open the Session's Project: the tab of the project the session's chat counts to.
pub const OPEN_SESSION_PROJECT: &str = "codeArena.projects.openSessionProject";
/// The kind of tab, and what its paths begin with.
pub const KIND: &str = "project";

/// The time windows, as the driver names them and the page says them.
pub const WINDOWS: [(&str, &str); 5] = [
    ("24h", "Last 24 hours"),
    ("7d", "Last 7 days"),
    ("30d", "Last 30 days"),
    ("90d", "Last 90 days"),
    ("all", "All time"),
];
/// The window a tab shows first, as Arena's page.
const FIRST_WINDOW: &str = "30d";
/// What a click on a chat says while an answer is written.
const BUSY: &str = "Wait for the answer, or stop it, to continue a chat from Arena.";

/// The page's sections, as its tabs name them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Section {
    #[default]
    Overview,
    Work,
    Contents,
    People,
    Settings,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Overview => "Overview",
            Section::Work => "Goals and tasks",
            Section::Contents => "In it",
            Section::People => "People",
            Section::Settings => "Settings",
        }
    }
}

/// The window's tabs of projects: each one's last page, name, section and time window, by the project's id.
#[derive(Clone, Copy)]
pub struct ProjectTabs {
    pub pages: RwSignal<HashMap<String, Value>>,
    pub names: RwSignal<HashMap<String, String>>,
    pub sections: RwSignal<HashMap<String, Section>>,
    pub windows: RwSignal<HashMap<String, &'static str>>,
}

impl crate::ext::State for ProjectTabs {
    fn new(ui: Ui) -> Self {
        ProjectTabs {
            pages: ui.scope.create_rw_signal(HashMap::new()),
            names: ui.scope.create_rw_signal(HashMap::new()),
            sections: ui.scope.create_rw_signal(HashMap::new()),
            windows: ui.scope.create_rw_signal(HashMap::new()),
        }
    }
}

fn state(ui: Ui) -> ProjectTabs {
    ui.state::<ProjectTabs>()
}

/// A map's entry set, only when it changes (what reads the map is built again on each set).
fn put<V: PartialEq + 'static>(map: RwSignal<HashMap<String, V>>, key: &str, value: V) {
    if map.with_untracked(|m| m.get(key) != Some(&value)) {
        map.update(|m| {
            m.insert(key.to_string(), value);
        });
    }
}

fn window_of(ui: Ui, id: &str) -> &'static str {
    state(ui).windows.with_untracked(|w| w.get(id).copied()).unwrap_or(FIRST_WINDOW)
}

/// The project's page asked of Arena again, for the window its tab shows.
fn ask(ui: Ui, send: &Send, id: &str) {
    send(json!({"type": "project_view", "id": id, "window": window_of(ui, id)}));
}

/// A project's tab shown (made when it is not open), named until Arena says its name.
pub fn open(ui: Ui, id: &str, name: &str) {
    if !name.is_empty() {
        put(state(ui).names, id, name.to_string());
    }
    kinds::open(ui, &format!("{KIND}:{id}"));
}

/// The tab of the project the session counts to; the pick of one when it is in none.
fn open_session_project(ui: Ui, send: &Send) {
    let current = assistants::state(ui).projects.with_untracked(|p| p.as_ref().and_then(|p| p.current.clone()));
    match current {
        Some((id, name)) => open(ui, &id, &name),
        None => {
            toast::info(ui, "This session is in no project.");
            assistants::pick_project(ui, send);
        }
    }
}

// The words and numbers drawn, worked out apart from the views so they are tested.

/// Dollars as Arena's page writes them: two decimals with thousands' commas, tiny amounts with three digits.
pub fn money(v: f64) -> String {
    if v != 0.0 && v.abs() < 0.01 {
        return format!("${}", format!("{:.2e}", v).parse::<f64>().unwrap_or(v));
    }
    let cents = (v.abs() * 100.0).round() as u64;
    let sign = if v < 0.0 { "-" } else { "" };
    format!("{sign}${}.{:02}", commas(cents / 100), cents % 100)
}

fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A number short: 950, 12.3K, 4.5M, 1.2B.
pub fn short(v: f64) -> String {
    let (n, unit) = match v.abs() {
        a if a >= 1e9 => (v / 1e9, "B"),
        a if a >= 1e6 => (v / 1e6, "M"),
        a if a >= 1e3 => (v / 1e3, "K"),
        _ => return format!("{}", v.round() as i64),
    };
    let one = format!("{n:.1}");
    format!("{}{unit}", one.strip_suffix(".0").unwrap_or(&one))
}

/// A count: with commas, short from ten thousand.
pub fn count(v: f64) -> String {
    if v >= 10_000.0 { short(v) } else { commas(v.max(0.0).round() as u64) }
}

/// Seconds as people read them: 12 min, 3 h 05 min.
pub fn hours(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().max(0.0) as u64;
    if minutes < 60 { format!("{minutes} min") } else { format!("{} h {:02} min", minutes / 60, minutes % 60) }
}

/// One of the Overview's numbers: its name, its value, a line under it, and what the pointer says of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub label: &'static str,
    pub value: String,
    pub hint: String,
    pub tip: &'static str,
}

fn stat(label: &'static str, value: String, hint: String) -> Stat {
    Stat { label, value, hint, tip: "" }
}

/// The Overview's numbers for a report, as Arena's page shows them.
pub fn stats(r: &Value) -> Vec<Stat> {
    let n = |k: &str| r[k].as_f64().unwrap_or(0.0);
    let models = r["models"].as_array().map_or(0, Vec::len);
    let (goals, goals_done, tasks, tasks_done) = (n("goals"), n("goals_done"), n("tasks"), n("tasks_done"));
    let done = if goals > 0.0 {
        Some((100.0 * goals_done / goals).round())
    } else if tasks > 0.0 {
        Some((100.0 * tasks_done / tasks).round())
    } else {
        None
    };
    vec![
        stat("Cost", money(n("cost")), String::new()),
        stat(
            "Tokens",
            short(n("input") + n("cached") + n("output")),
            format!(
                "{} in ({} cached), {} out",
                short(n("input") + n("cached")),
                short(n("cached")),
                short(n("output"))
            ),
        ),
        stat("Requests", count(n("requests")), format!("{models} model{}", if models == 1 { "" } else { "s" })),
        stat("People", count(n("people")), format!("{} messages", count(n("messages")))),
        Stat {
            tip: "People reading the answers and writing back (a longer break counts a minute)",
            ..stat("Active time", hours(n("active")), String::new())
        },
        Stat {
            tip: "The models answering, requests at once counted once",
            ..stat("Agent time", hours(n("agent")), String::new())
        },
        Stat {
            tip: "People waiting for the answers: from each question to its answer's end",
            ..stat("Waiting", hours(n("waiting")), String::new())
        },
        stat(
            "Goals done",
            format!("{} of {}", goals_done as u64, goals as u64),
            done.map_or("No goals yet".into(), |d| format!("{d}% done")),
        ),
        stat(
            "Tasks done",
            format!("{} of {}", tasks_done as u64, tasks as u64),
            format!("{} in this time; {} merged", n("tasks_in_range") as u64, r["merged"].as_u64().unwrap_or(0)),
        ),
    ]
}

/// Whether a report has nothing in its window.
pub fn nothing_in(r: &Value) -> bool {
    r["requests"].as_f64().unwrap_or(0.0) == 0.0 && r["messages"].as_f64().unwrap_or(0.0) == 0.0
}

/// The budget's line: what was spent of it this month.
pub fn budget_line(r: &Value) -> Option<(String, f64)> {
    let b = r["budget"].as_object()?;
    let n = |k: &str| b.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let percent = n("percent");
    Some((format!("{} of {} this month ({}%)", money(n("spent")), money(n("monthly")), percent.round()), percent))
}

/// What the "This session" card offers.
#[derive(Clone, Debug, PartialEq)]
pub enum Offer {
    TakeOut,
    PutIn,
    /// Why nothing may be done.
    Words(&'static str),
}

/// The "This session" card: what is said of the session open now and this project, and what it offers.
pub fn this_session(id: &str, project: &Value, current: Option<&(String, String)>) -> (String, Offer) {
    if current.is_some_and(|(c, _)| c == id) {
        return (
            "It counts to this project: what it uses shows here within seconds, and its chat in Arena is in it. The \
             next sessions in this folder start in it."
                .into(),
            Offer::TakeOut,
        );
    }
    let said = match current {
        Some((_, name)) if !name.is_empty() => format!("It counts to {name}."),
        Some(_) => "It counts to another project.".into(),
        None => "It is in no project.".into(),
    };
    let archived = project["status"] == "archived";
    let may = matches!(project["role"].as_str(), Some("owner" | "contributor")) && !archived;
    let offer = match (may, archived) {
        (true, _) => Offer::PutIn,
        (false, true) => Offer::Words("It is archived: nothing goes in it."),
        (false, false) => Offer::Words("Viewers see it; its contributors and owners put sessions in it."),
    };
    (said, offer)
}

/// The words after the project's name: its role, global, archived.
pub fn tags(project: &Value) -> String {
    let mut out = vec![role_label(project["role"].as_str().unwrap_or("viewer"))];
    if project["global"] == true {
        out.push("Global");
    }
    if project["status"] == "archived" {
        out.push("Archived");
    }
    out.join(" \u{b7} ")
}

pub fn role_label(role: &str) -> &'static str {
    match role {
        "owner" => "Owner",
        "contributor" => "Contributor",
        _ => "Viewer",
    }
}

/// A goal's icon and words, by its status.
pub fn goal_look(status: &str) -> (&'static str, &'static str) {
    match status {
        "done" => ("pass-filled", "Done"),
        "doing" => ("circle-large-filled", "Doing"),
        "dropped" => ("circle-slash", "Dropped"),
        _ => ("circle-large", "Planned"),
    }
}

/// A chat's icon by its kind: a session of Code Arena's, a room, or a chat.
pub fn chat_icon(kind: &str) -> &'static str {
    match kind {
        "session" => "terminal",
        "room" => "organization",
        _ => "comment-discussion",
    }
}

/// The settings' rows an owner reads: each one's name and value.
pub fn settings_rows(p: &Value) -> Vec<(&'static str, String)> {
    let text = |k: &str| p[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let none = || "\u{2014}".to_string();
    vec![
        ("Name", text("name").unwrap_or_else(none)),
        ("Description", text("description").unwrap_or_else(none)),
        ("Starts on", text("starts_on").unwrap_or_else(none)),
        ("Due on", text("due_on").unwrap_or_else(none)),
        ("Monthly budget", p["budget"].as_f64().filter(|b| *b > 0.0).map_or_else(|| "No budget".into(), money)),
        ("Alert at", p["alert_percent"].as_f64().map_or_else(none, |a| format!("{}% of the budget", a.round()))),
        ("At the budget", if p["stop_at_budget"] == true { "Requests stop".into() } else { "Requests go on".into() }),
        ("Who sees it", if p["global"] == true { "Everyone".into() } else { "Its people".into() }),
        ("Status", if p["status"] == "archived" { "Archived".into() } else { "Active".into() }),
    ]
}

// The views.

fn words(t: Theme, text: String, size: f32) -> impl IntoView {
    label(move || text.clone()).style(move |s| {
        s.font_size(size).line_height(1.4).color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0)
    })
}

fn heading(t: Theme, text: &'static str) -> impl IntoView {
    label(move || text).style(move |s| bold(s).font_size(14.0).color(t.get().fg).padding_bottom(6.0))
}

/// A card: a bordered box, as Arena's page groups what it shows.
fn card(t: Theme, body: impl IntoView + 'static) -> impl IntoView {
    container(body).style(move |s| {
        let c = t.get();
        s.width_full()
            .padding(14.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_LG)
            .border_color(c.widget_border)
            .min_width(0.0)
    })
}

/// The tab: the project's name over its sections' tabs, and the section shown.
fn tab_view(ui: Ui, send: Send, tab: &Tab) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    let id = tab.file.clone();
    ask(ui, &send, &id);
    let key = id.clone();
    let reply = create_memo(move |_| st.pages.with(|p| p.get(&key).cloned()));
    let key = id.clone();
    let section = create_memo(move |_| st.sections.with(|s| s.get(&key).copied().unwrap_or_default()));
    let owner = create_memo(move |_| reply.with(|r| r.as_ref().is_some_and(|r| r["project"]["owner"] == true)));
    let head = header(ui, send.clone(), id.clone(), reply);
    let tabs = h_stack_from_iter(
        [Section::Overview, Section::Work, Section::Contents, Section::People, Section::Settings]
            .into_iter()
            .map(|me| section_tab(t, st, id.clone(), section, owner, me)),
    )
    .style(move |s| s.gap(20.0).width_full().border_bottom(1.0).border_color(t.get().panel_border).margin_bottom(16.0));
    let body_key = create_memo(move |_| (section.get(), reply.get()));
    let (ui2, send2, id2) = (ui, send.clone(), id.clone());
    let body =
        dyn_container(move || body_key.get(), move |(section, reply)| body(ui2, send2.clone(), &id2, section, reply))
            .style(|s| s.width_full().min_width(0.0));
    let page = v_stack((head, tabs, body)).style(|s| s.width_full().max_width(1100.0).padding(24.0).min_width(0.0));
    scroll(container(page).style(|s| s.width_full().justify_center()))
        .style(move |s| s.size_full().background(t.get().editor_bg).color(t.get().editor_fg))
        .into_any()
}

/// The project's name, its tags and description, with Refresh and Open in Arena.
fn header(ui: Ui, send: Send, id: String, reply: floem::reactive::Memo<Option<Value>>) -> impl IntoView {
    let t = ui.colors;
    let st = state(ui);
    let key = id.clone();
    let name = create_memo(move |_| {
        reply
            .with(|r| r.as_ref().and_then(|r| r["project"]["name"].as_str().map(str::to_string)))
            .unwrap_or_else(|| st.names.with(|n| n.get(&key).cloned()).unwrap_or_else(|| "Project".into()))
    });
    let tags_of = create_memo(move |_| {
        reply.with(|r| r.as_ref().filter(|r| r["project"].is_object()).map(|r| tags(&r["project"]))).unwrap_or_default()
    });
    let about = create_memo(move |_| {
        reply
            .with(|r| r.as_ref().and_then(|r| r["project"]["description"].as_str().map(str::to_string)))
            .unwrap_or_default()
    });
    let url = create_memo(move |_| reply.with(|r| r.as_ref().and_then(|r| r["url"].as_str().map(str::to_string))));
    let again = send.clone();
    let refresh = tooltip(action(t, "refresh", move || ask(ui, &again, &id)), || label(|| "Refresh"));
    let arena = tooltip(
        action(t, "link-external", move || {
            if let Some(u) = url.get_untracked() {
                crate::citations::browse(&u);
            }
        }),
        || label(|| "Open in Arena"),
    )
    .style(move |s| s.apply_if(url.with(Option::is_none), |s| s.hide()));
    let title = h_stack((
        icon("project", 20.0).style(move |s| s.color(t.get().icon).flex_shrink(0.0_f32)),
        label(move || name.get()).style(move |s| bold(s).font_size(20.0).color(t.get().fg).min_width(0.0)),
        label(move || tags_of.get()).style(move |s| s.font_size(12.0).color(t.get().desc).margin_left(4.0)),
        empty().style(|s| s.flex_grow(1.0_f32)),
        refresh,
        arena,
    ))
    .style(|s| s.items_center().gap(8.0).width_full());
    let about = label(move || about.get()).style(move |s| {
        s.font_size(13.0)
            .line_height(1.4)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .padding_top(4.0)
            .apply_if(about.with(String::is_empty), |s| s.hide())
    });
    v_stack((title, about)).style(|s| s.width_full().padding_bottom(12.0))
}

/// One of the sections' tabs, drawn as VS Code's settings editor draws its scopes: lit and underlined when shown.
fn section_tab(
    t: Theme,
    st: ProjectTabs,
    id: String,
    shown: floem::reactive::Memo<Section>,
    owner: floem::reactive::Memo<bool>,
    me: Section,
) -> impl IntoView {
    label(move || me.title()).on_click_stop(move |_| put(st.sections, &id, me)).style(move |s| {
        let c = t.get();
        let s = s
            .font_size(13.0)
            .padding_vert(6.0)
            .border_bottom(1.0)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .apply_if(me == Section::Settings && !owner.get(), |s| s.hide());
        if shown.get() == me {
            s.color(c.panel_title).border_color(c.panel_title_border)
        } else {
            s.color(c.panel_title_inactive).border_color(floem::peniko::Color::TRANSPARENT).hover(|s| s.color(c.fg))
        }
    })
}

/// The section shown: Arena's words while it is asked or when it did not answer.
fn body(ui: Ui, send: Send, id: &str, section: Section, reply: Option<Value>) -> floem::AnyView {
    let t = ui.colors;
    let Some(reply) = reply else {
        return words(t, assistants::ASKING.into(), 13.0).into_any();
    };
    if reply["project"].is_null() {
        let said = reply["problem"].as_str().unwrap_or("Arena did not show the project.").to_string();
        let (again, id) = (send.clone(), id.to_string());
        return v_stack((words(t, said, 13.0), container(button(t, "Try Again", false, move || ask(ui, &again, &id)))))
            .style(|s| s.gap(10.0).width_full())
            .into_any();
    }
    match section {
        Section::Overview => overview(ui, send, id, &reply),
        Section::Work => work(t, &reply["project"]),
        Section::Contents => contents(ui, send, id, &reply["project"]),
        Section::People => people(t, &reply["project"]),
        Section::Settings => settings(t, &reply),
    }
}

/// A dropdown as VS Code draws one: the choice in force and a chevron; a press opens the choices.
fn dropdown(
    ui: Ui,
    words: String,
    lead: &'static str,
    choices: impl Fn() -> Vec<popup::Item> + 'static,
) -> impl IntoView {
    let t = ui.colors;
    let view = h_stack((
        icon(lead, 14.0).style(move |s| s.color(t.get().icon).apply_if(lead.is_empty(), |s| s.hide())),
        label(move || words.clone()),
        icon("chevron-down", 14.0).style(move |s| s.color(t.get().icon)),
    ));
    let at = view.id();
    view.on_click_stop(move |_| popup::open(ui, At::under(at), choices())).style(move |s| {
        let c = t.get();
        s.height(crate::widgets::look::H_LG)
            .gap(6.0)
            .padding_horiz(8.0)
            .items_center()
            .font_size(13.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_MD)
            .border_color(c.input_border)
            .background(c.input_bg)
            .color(c.input_fg)
            .cursor(CursorStyle::Pointer)
    })
}

/// Overview: the window and Export, the budget, the numbers, then the people, the models and where it came from.
fn overview(ui: Ui, send: Send, id: &str, reply: &Value) -> floem::AnyView {
    let t = ui.colors;
    let window = window_of(ui, id);
    let said = WINDOWS.iter().find(|(w, _)| *w == window).map_or("Last 30 days", |(_, s)| s).to_string();
    let (pick_id, pick_send) = (id.to_string(), send.clone());
    let pick = dropdown(ui, said, "calendar", move || {
        WINDOWS
            .iter()
            .map(|(w, words)| {
                let (id, send, w) = (pick_id.clone(), pick_send.clone(), *w);
                popup::entry(words, move || {
                    put(state(ui).windows, &id, w);
                    ask(ui, &send, &id);
                })
                .radio(w == window_of(ui, &pick_id))
                .into()
            })
            .collect()
    });
    let (export_id, export_send) = (id.to_string(), send.clone());
    let export = dropdown(ui, "Export".into(), "desktop-download", move || {
        let formats = [("pdf", "PDF report"), ("xlsx", "Excel workbook (.xlsx)"), ("csv", "CSV")];
        let mut items = vec![popup::entry("For the time window shown", || {}).enabled(false).into(), popup::line()];
        items.extend(formats.into_iter().map(|(f, words)| {
            let (id, send) = (export_id.clone(), export_send.clone());
            popup::entry(words, move || {
                send(json!({"type": "project_export", "id": id, "format": f, "window": window_of(ui, &id), "to": ""}));
            })
            .into()
        }));
        items
    });
    let bar = h_stack((pick, export)).style(|s| s.gap(8.0).items_center().padding_bottom(14.0));
    let r = &reply["report"];
    if r.is_null() {
        let said = reply["report_problem"].as_str().unwrap_or(assistants::ASKING).to_string();
        return v_stack((bar, words(t, said, 13.0))).style(|s| s.width_full()).into_any();
    }
    let budget = budget_line(r).map(|(line, percent)| {
        let fill = (percent / 100.0).clamp(0.0, 1.0);
        let over = percent >= r["budget"]["alert"].as_f64().filter(|a| *a > 0.0).unwrap_or(80.0);
        card(
            t,
            v_stack((
                label(move || format!("Budget: {line}")).style(move |s| s.font_size(13.0).color(t.get().fg)),
                container(empty().style(move |s| {
                    let c = t.get();
                    s.height_full()
                        .width_pct(fill * 100.0)
                        .border_radius(crate::widgets::look::R_SM)
                        .background(if over { c.charts_orange } else { c.charts_blue })
                }))
                .style(move |s| {
                    s.width_full().height(4.0).border_radius(crate::R_MARK).background(t.get().widget_border)
                }),
            ))
            .style(|s| s.gap(8.0).width_full()),
        )
        .style(|s| s.margin_bottom(14.0))
    });
    let grid = h_stack_from_iter(stats(r).into_iter().map(|s| stat_card(t, s)))
        .style(|s| s.flex_wrap(floem::style::FlexWrap::Wrap).gap(12.0).width_full().padding_bottom(14.0));
    let empty_note = nothing_in(r).then(|| {
        card(
            t,
            v_stack((
                label(|| "Nothing in this time").style(move |s| bold(s).font_size(13.0).color(t.get().fg)),
                words(t, "Its chats' and sessions' requests show up here within a minute.".into(), 12.0),
            ))
            .style(|s| s.gap(4.0)),
        )
        .style(|s| s.margin_bottom(14.0))
    });
    let people_note = if r["people_hidden"] == true {
        "Your own share. Each person\u{2019}s is for the project\u{2019}s owners."
    } else {
        "Each person\u{2019}s requests, what they cost, and their time in the project."
    };
    let tables = v_stack((
        uses_card(t, "People", Some(people_note), &r["people_rows"], "No one in this time."),
        h_stack((
            uses_card(t, "Models", None, &r["models"], "No model in this time."),
            uses_card(t, "Where it came from", None, &r["surfaces"], "Nothing in this time."),
        ))
        .style(|s| s.gap(12.0).width_full()),
    ))
    .style(|s| s.gap(12.0).width_full());
    v_stack((
        bar,
        budget.map_or_else(|| empty().into_any(), IntoView::into_any),
        grid,
        empty_note.map_or_else(|| empty().into_any(), IntoView::into_any),
        tables,
    ))
    .style(|s| s.width_full())
    .into_any()
}

fn stat_card(t: Theme, s: Stat) -> floem::AnyView {
    let Stat { label: name, value, hint, tip } = s;
    let no_hint = hint.is_empty();
    let body = v_stack((
        label(move || name).style(move |s| s.font_size(12.0).color(t.get().desc)),
        label(move || value.clone()).style(move |s| bold(s).font_size(20.0).color(t.get().fg)),
        label(move || hint.clone()).style(move |s| {
            s.font_size(11.0).color(t.get().desc).text_overflow(TextOverflow::Ellipsis).apply_if(no_hint, |s| s.hide())
        }),
    ))
    .style(move |s| {
        let c = t.get();
        s.gap(2.0)
            .width(200.0)
            .padding(12.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_LG)
            .border_color(c.widget_border)
    });
    if tip.is_empty() { body.into_any() } else { tooltip(body, move || label(move || tip)).into_any() }
}

/// A table of uses: by whom or what, its requests, tokens and cost.
fn uses_card(
    t: Theme,
    title: &'static str,
    note: Option<&'static str>,
    rows: &Value,
    none: &'static str,
) -> floem::AnyView {
    let rows = rows.as_array().cloned().unwrap_or_default();
    let cell = move |text: String, width: f64, head: bool| {
        label(move || text.clone()).style(move |s| {
            let s = s.font_size(12.0).color(if head { t.get().desc } else { t.get().fg });
            if width > 0.0 {
                s.width(width).justify_end().flex_shrink(0.0_f32)
            } else {
                s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)
            }
        })
    };
    let line = move |a: String, b: String, c: String, d: String, head: bool| {
        h_stack((cell(a, 0.0, head), cell(b, 80.0, head), cell(c, 80.0, head), cell(d, 90.0, head))).style(move |s| {
            s.width_full().gap(8.0).padding_vert(3.0).border_bottom(1.0).border_color(t.get().widget_border)
        })
    };
    let body: floem::AnyView = if rows.is_empty() {
        words(t, none.into(), 12.0).into_any()
    } else {
        let head = line("Name".into(), "Requests".into(), "Tokens".into(), "Cost".into(), true);
        let list = v_stack_from_iter(rows.iter().map(|u| {
            let n = |k: &str| u[k].as_f64().unwrap_or(0.0);
            line(
                u["name"].as_str().unwrap_or("").to_string(),
                count(n("requests")),
                short(n("tokens")),
                money(n("cost")),
                false,
            )
        }));
        v_stack((head, list)).style(|s| s.width_full()).into_any()
    };
    card(
        t,
        v_stack((
            heading(t, title),
            note.map_or_else(
                || empty().into_any(),
                |n| words(t, n.into(), 12.0).style(|s| s.padding_bottom(6.0)).into_any(),
            ),
            body,
        ))
        .style(|s| s.width_full()),
    )
    .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0))
    .into_any()
}

/// Goals and tasks: each goal with its status and its tasks, then the tasks of no goal.
fn work(t: Theme, p: &Value) -> floem::AnyView {
    let goals = p["goals"].as_array().cloned().unwrap_or_default();
    let loose = p["tasks"].as_array().cloned().unwrap_or_default();
    if goals.is_empty() && loose.is_empty() {
        return words(t, "No goals or tasks yet: the model sets them as it works in the project.".into(), 13.0)
            .into_any();
    }
    let task = move |k: &Value| {
        let done = k["done"] == true;
        let title = k["title"].as_str().unwrap_or("").to_string();
        let who = k["assignee"].as_str().unwrap_or("").to_string();
        h_stack((
            icon(if done { "pass" } else { "circle-large" }, 14.0)
                .style(move |s| s.color(if done { t.get().charts_green } else { t.get().icon }).flex_shrink(0.0_f32)),
            label(move || title.clone()).style(move |s| {
                s.font_size(13.0)
                    .color(if done { t.get().desc } else { t.get().fg })
                    .min_width(0.0)
                    .text_overflow(TextOverflow::Wrap)
            }),
            label(move || who.clone()).style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
        ))
        .style(|s| s.gap(6.0).items_center().padding_vert(2.0).padding_left(22.0))
    };
    let goal = move |g: &Value| {
        let (glyph, said) = goal_look(g["status"].as_str().unwrap_or(""));
        let title = g["title"].as_str().unwrap_or("").to_string();
        let due = g["due_on"].as_str().map(|d| format!(" \u{b7} due {d}")).unwrap_or_default();
        let tasks = g["tasks"].as_array().cloned().unwrap_or_default();
        let done = glyph == "pass-filled";
        v_stack((
            h_stack((
                icon(glyph, 16.0).style(move |s| {
                    s.color(if done { t.get().charts_green } else { t.get().charts_blue }).flex_shrink(0.0_f32)
                }),
                label(move || title.clone()).style(move |s| bold(s).font_size(13.0).color(t.get().fg).min_width(0.0)),
                label(move || format!("{said}{due}")).style(move |s| s.font_size(12.0).color(t.get().desc)),
            ))
            .style(|s| s.gap(6.0).items_center().padding_vert(3.0)),
            v_stack_from_iter(tasks.iter().map(task)),
        ))
        .style(|s| s.padding_bottom(8.0))
    };
    let goals_card = (!goals.is_empty()).then(|| {
        card(t, v_stack((heading(t, "Goals"), v_stack_from_iter(goals.iter().map(goal)))).style(|s| s.width_full()))
    });
    let loose_card = (!loose.is_empty()).then(|| {
        card(
            t,
            v_stack((heading(t, "Tasks of no goal"), v_stack_from_iter(loose.iter().map(task))))
                .style(|s| s.width_full()),
        )
    });
    v_stack((
        goals_card.map_or_else(|| empty().into_any(), IntoView::into_any),
        loose_card.map_or_else(|| empty().into_any(), IntoView::into_any),
    ))
    .style(|s| s.gap(12.0).width_full())
    .into_any()
}

/// In it: the "This session" card, the chats and sessions (the person's own continued here), the repositories,
/// and the assistants, skills and apps.
fn contents(ui: Ui, send: Send, id: &str, p: &Value) -> floem::AnyView {
    let t = ui.colors;
    let session = this_session_card(ui, send.clone(), id.to_string(), p.clone());
    let chats = p["chats"].as_array().cloned().unwrap_or_default();
    let others = p["others"].as_array().cloned().unwrap_or_default();
    let chat_rows: floem::AnyView = if chats.is_empty() && others.is_empty() {
        words(t, "No chats or sessions in it yet.".into(), 12.0).into_any()
    } else {
        let send = send.clone();
        let list = dyn_stack(
            move || chats.clone(),
            |c| format!("{}|{}|{}", c["id"], c["title"], c["now"]),
            move |c| chat_row(ui, send.clone(), c),
        )
        .style(|s| s.flex_col().width_full());
        let others = v_stack_from_iter(others.iter().map(|o| {
            let n = o["count"].as_u64().unwrap_or(0);
            let said = format!("{}: {n} chat{}", o["person"].as_str().unwrap_or(""), if n == 1 { "" } else { "s" });
            words(t, said, 12.0).style(|s| s.padding_horiz(6.0))
        }));
        v_stack((list, others)).style(|s| s.width_full()).into_any()
    };
    let chats_card = card(t, v_stack((heading(t, "Chats and sessions"), chat_rows)).style(|s| s.width_full()));
    let list_of = |key: &str, line: &dyn Fn(&Value) -> String| -> Vec<String> {
        p[key].as_array().map(|a| a.iter().map(line).collect()).unwrap_or_default()
    };
    let repos = list_of("repositories", &|r| r.as_str().unwrap_or("").to_string());
    let items = list_of("items", &|i| {
        let kind = match i["kind"].as_str() {
            Some("assistant") => "Assistant",
            Some("skill") => "Skill",
            _ => "App",
        };
        format!("{kind}: {}", i["name"].as_str().unwrap_or(""))
    });
    let simple = move |title: &'static str, glyph: &'static str, rows: Vec<String>, none: &'static str| {
        let body: floem::AnyView = if rows.is_empty() {
            words(t, none.into(), 12.0).into_any()
        } else {
            v_stack_from_iter(rows.into_iter().map(move |r| {
                h_stack((
                    icon(glyph, 14.0).style(move |s| s.color(t.get().icon)),
                    label(move || r.clone()).style(move |s| s.font_size(13.0).color(t.get().fg)),
                ))
                .style(|s| s.gap(6.0).items_center().padding_vert(2.0))
            }))
            .into_any()
        };
        card(t, v_stack((heading(t, title), body)).style(|s| s.width_full()))
    };
    v_stack((
        session,
        chats_card,
        h_stack((
            simple("Repositories", "repo", repos, "No repository in it."),
            simple("Assistants, skills and apps", "extensions", items, "None in it."),
        ))
        .style(|s| s.gap(12.0).width_full()),
    ))
    .style(|s| s.gap(12.0).width_full())
    .into_any()
}

/// "This session": in this project, or put in it; built again only when the session's project changes.
fn this_session_card(ui: Ui, send: Send, id: String, p: Value) -> impl IntoView {
    let t = ui.colors;
    let projects = assistants::state(ui).projects;
    let current = create_memo(move |_| projects.with(|p| p.as_ref().and_then(|p| p.current.clone())));
    dyn_container(
        move || current.get(),
        move |current| {
            let (said, offer) = this_session(&id, &p, current.as_ref());
            let (send, id) = (send.clone(), id.clone());
            let act: floem::AnyView = match offer {
                Offer::TakeOut => button(t, "Take this session out", false, move || {
                    send(json!({"type": "project_put_session", "id": id, "on": false}));
                })
                .into_any(),
                Offer::PutIn => button(t, "Put this session in it", true, move || {
                    send(json!({"type": "project_put_session", "id": id, "on": true}));
                })
                .into_any(),
                Offer::Words(w) => words(t, w.into(), 12.0).into_any(),
            };
            card(
                t,
                v_stack((
                    h_stack((icon("terminal", 16.0).style(move |s| s.color(t.get().icon)), heading(t, "This session")))
                        .style(|s| s.gap(6.0).items_center()),
                    words(t, said, 12.0),
                    container(act).style(|s| s.padding_top(10.0)),
                ))
                .style(|s| s.width_full()),
            )
            .into_any()
        },
    )
    .style(|s| s.width_full())
}

/// A chat or session in the project: the person's own continues in the chat here, a room opens in Arena, the
/// session open now is marked "open now".
fn chat_row(ui: Ui, send: Send, c: Value) -> impl IntoView {
    let t = ui.colors;
    let kind = c["kind"].as_str().unwrap_or("chat").to_string();
    let title = c["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("Untitled").to_string();
    let (now, mine) = (c["now"] == true, c["mine"] == true);
    let url = c["url"].as_str().map(str::to_string);
    let chat = c["id"].as_str().unwrap_or("").to_string();
    let tip = if now {
        "The session open now".to_string()
    } else if url.is_some() {
        "Opens in Arena".to_string()
    } else if mine {
        format!("Continue {title} in the chat")
    } else {
        String::new()
    };
    let may = now || url.is_some() || mine;
    let glyph = chat_icon(&kind);
    let row = h_stack((
        icon(glyph, 14.0).style(move |s| s.color(t.get().icon).flex_shrink(0.0_f32)),
        label(move || title.clone())
            .style(move |s| s.font_size(13.0).color(t.get().fg).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
        label(|| "open now").style(move |s| s.font_size(12.0).color(t.get().link).apply_if(!now, |s| s.hide())),
        icon("link-external", 12.0).style(move |s| s.color(t.get().desc).apply_if(!kind.eq("room"), |s| s.hide())),
    ))
    .on_click_stop(move |_| {
        if now {
            crate::commands::run(ui, &send, crate::workbench::SHOW_AGENT);
        } else if let Some(u) = &url {
            crate::citations::browse(u);
        } else if mine {
            if ui.running.get_untracked() {
                toast::info(ui, BUSY);
            } else {
                send(json!({"type": "arena_chat_open", "id": chat}));
                crate::commands::run(ui, &send, crate::workbench::SHOW_AGENT);
            }
        }
    })
    .style(move |s: Style| {
        s.gap(8.0)
            .items_center()
            .width_full()
            .padding_horiz(6.0)
            .padding_vert(4.0)
            .border_radius(crate::widgets::look::R_SM)
            .apply_if(may, |s| s.cursor(CursorStyle::Pointer).hover(|s| s.background(t.get().list_hover)))
    });
    if tip.is_empty() {
        row.into_any()
    } else {
        tooltip(row, move || {
            let tip = tip.clone();
            label(move || tip.clone())
        })
        .into_any()
    }
}

/// People: each person and group in it, with their role.
fn people(t: Theme, p: &Value) -> floem::AnyView {
    let members = p["members"].as_array().cloned().unwrap_or_default();
    let body: floem::AnyView = if members.is_empty() {
        words(t, "No one is in it but its owner.".into(), 12.0).into_any()
    } else {
        dyn_stack(
            move || members.clone(),
            |m| format!("{}|{}|{}", m["name"], m["email"], m["role"]),
            move |m| {
                let name = m["name"].as_str().unwrap_or("").to_string();
                let email = m["email"].as_str().unwrap_or("").to_string();
                let role = role_label(m["role"].as_str().unwrap_or(""));
                let glyph = if m["group"] == true { "organization" } else { "account" };
                h_stack((
                    icon(glyph, 16.0).style(move |s| s.color(t.get().icon).flex_shrink(0.0_f32)),
                    label(move || name.clone()).style(move |s| s.font_size(13.0).color(t.get().fg)),
                    label(move || email.clone()).style(move |s| {
                        s.font_size(12.0)
                            .color(t.get().desc)
                            .flex_grow(1.0_f32)
                            .min_width(0.0)
                            .text_overflow(TextOverflow::Ellipsis)
                    }),
                    label(move || role).style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
                ))
                .style(move |s| {
                    s.gap(8.0)
                        .items_center()
                        .width_full()
                        .padding_vert(4.0)
                        .border_bottom(1.0)
                        .border_color(t.get().widget_border)
                })
            },
        )
        .style(|s| s.flex_col().width_full())
        .into_any()
    };
    card(t, v_stack((heading(t, "People and groups"), body)).style(|s| s.width_full())).into_any()
}

/// Settings, for its owners: what is set, and Edit in Arena (where they are changed).
fn settings(t: Theme, reply: &Value) -> floem::AnyView {
    let rows = settings_rows(&reply["project"]);
    let url = reply["url"].as_str().map(str::to_string);
    let list = v_stack_from_iter(rows.into_iter().map(move |(name, value)| {
        h_stack((
            label(move || name).style(move |s| s.font_size(13.0).color(t.get().desc).width(160.0).flex_shrink(0.0_f32)),
            label(move || value.clone())
                .style(move |s| s.font_size(13.0).color(t.get().fg).min_width(0.0).text_overflow(TextOverflow::Wrap)),
        ))
        .style(|s| s.gap(8.0).padding_vert(4.0).width_full())
    }));
    let edit = match url {
        Some(u) => button(t, "Edit in Arena", false, move || crate::citations::browse(&u)).into_any(),
        None => empty().into_any(),
    };
    card(
        t,
        v_stack((heading(t, "The project"), list, container(edit).style(|s| s.padding_top(10.0))))
            .style(|s| s.width_full()),
    )
    .into_any()
}

/// What it adds to the window's registries, once at start: the tab's kind, Open the Session's Project, and the
/// page asked again after each turn of a session in it.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    kinds::add(
        kinds::kind(
            KIND,
            |ui, id| state(ui).names.with(|n| n.get(id).cloned()).unwrap_or_else(|| "Project".into()),
            tab_view,
        )
        .icon("project")
        .kept(|ui, _send, path| kinds::open(ui, path)),
    );
    add(command(OPEN_SESSION_PROJECT, "Projects", "Open the Session's Project", open_session_project)
        .when(|ui| assistants::state(ui).managed.get_untracked()));
    crate::ext::after("project_tab", |ui, m, send| {
        if m["type"] != "turn_end" {
            return;
        }
        let current = assistants::state(ui).projects.with_untracked(|p| p.as_ref().and_then(|p| p.current.clone()));
        if let Some((id, _)) = current
            && ui.tab(&format!("{KIND}:{id}")).is_some()
        {
            ask(ui, send, &id);
        }
    });
}

/// The session's messages that are this part's, taken in: a project's page (for the window its tab shows), and
/// what was said of putting the session in, taking it out and an export (a bubble, not a line in the chat).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str().unwrap_or("") {
        "project_view" => {
            let id = m["id"].as_str().unwrap_or("");
            if m["window"].as_str() == Some(window_of(ui, id)) {
                if let Some(name) = m["project"]["name"].as_str().filter(|n| !n.is_empty()) {
                    put(st.names, id, name.to_string());
                }
                put(st.pages, id, m.clone());
            }
            true
        }
        "notice" if matches!(m["of"].as_str(), Some("project_put_session" | "project_export")) => {
            let text = m["text"].as_str().unwrap_or("");
            if m["error"] == true {
                toast::error(ui, text);
            } else {
                toast::info(ui, text);
                if m["of"] == "project_put_session"
                    && let Some(id) = m["id"].as_str().filter(|id| ui.tab(&format!("{KIND}:{id}")).is_some())
                {
                    ask(ui, send, id);
                }
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_counts_and_times_read_as_on_arenas_page() {
        assert_eq!(
            (money(1234.5), money(0.0), money(0.00123)),
            ("$1,234.50".into(), "$0.00".into(), "$0.00123".into())
        );
        assert_eq!((short(950.0), short(12_345.0), short(4_000_000.0)), ("950".into(), "12.3K".into(), "4M".into()));
        assert_eq!((count(9_999.0), count(12_000.0)), ("9,999".into(), "12K".into()));
        assert_eq!((hours(720.0), hours(11_100.0)), ("12 min".into(), "3 h 05 min".into()));
    }

    #[test]
    fn the_overview_says_tokens_in_and_out_and_how_much_is_done() {
        let r = json!({"cost": 2.5, "input": 1000, "cached": 500, "output": 250, "requests": 4, "people": 1,
            "messages": 3, "goals": 4, "goals_done": 1, "tasks": 5, "tasks_done": 2, "tasks_in_range": 1, "merged": 2,
            "models": [{"name": "big"}]});
        let s = stats(&r);
        assert_eq!(s.iter().map(|s| s.label).collect::<Vec<_>>()[..3], ["Cost", "Tokens", "Requests"]);
        assert_eq!((s[1].value.as_str(), s[1].hint.as_str()), ("1.8K", "1.5K in (500 cached), 250 out"));
        assert_eq!(s[2].hint, "1 model");
        assert_eq!((s[7].value.as_str(), s[7].hint.as_str()), ("1 of 4", "25% done"));
        assert_eq!(s[8].hint, "1 in this time; 2 merged");
        assert!(!nothing_in(&r) && nothing_in(&json!({})));
        let none = stats(&json!({}));
        assert_eq!(none[7].hint, "No goals yet");
    }

    #[test]
    fn the_session_is_taken_out_put_in_or_told_why_not() {
        let open = json!({"role": "contributor", "status": "active"});
        let (said, offer) = this_session("p1", &open, Some(&("p1".into(), "Pay".into())));
        assert!(said.starts_with("It counts to this project") && offer == Offer::TakeOut);
        assert_eq!(
            this_session("p1", &open, Some(&("p2".into(), "Wiki".into()))),
            ("It counts to Wiki.".into(), Offer::PutIn)
        );
        let (said, offer) = this_session("p1", &json!({"role": "viewer", "status": "active"}), None);
        assert_eq!(said, "It is in no project.");
        assert_eq!(offer, Offer::Words("Viewers see it; its contributors and owners put sessions in it."));
        let (_, offer) = this_session("p1", &json!({"role": "owner", "status": "archived"}), None);
        assert_eq!(offer, Offer::Words("It is archived: nothing goes in it."));
    }

    #[test]
    fn a_budget_says_what_was_spent_of_it() {
        let r = json!({"budget": {"monthly": 100.0, "spent": 42.0, "percent": 42.0}});
        assert_eq!(budget_line(&r), Some(("$42.00 of $100.00 this month (42%)".into(), 42.0)));
        assert_eq!(budget_line(&json!({"budget": null})), None);
    }

    #[test]
    fn tags_goals_chats_and_settings_read_as_the_page_says_them() {
        assert_eq!(
            tags(&json!({"role": "owner", "global": true, "status": "archived"})),
            "Owner \u{b7} Global \u{b7} Archived"
        );
        assert_eq!((goal_look("done").1, goal_look("whatever").1), ("Done", "Planned"));
        assert_eq!(
            (chat_icon("session"), chat_icon("room"), chat_icon("chat")),
            ("terminal", "organization", "comment-discussion")
        );
        let rows = settings_rows(&json!({"name": "Pay", "budget": 50.0, "stop_at_budget": true}));
        assert_eq!(rows[0], ("Name", "Pay".to_string()));
        assert_eq!((rows[4].1.as_str(), rows[6].1.as_str()), ("$50.00", "Requests stop"));
        assert_eq!(rows[1].1, "\u{2014}");
    }
}
