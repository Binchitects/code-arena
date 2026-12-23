//! The Review view: a code review of the changes by a reviewer agent that reads only. The person picks what is
//! reviewed (the changes not yet committed, or this branch over another, main by default), and the model that reads
//! them when it is to be another than the settings' (`agent.routes`, its `review`), and whether security faults alone are
//! looked for, and presses Review;
//! while it runs the view says "Reviewing…" with its last steps, and Stop ends it (it stops by itself after 20
//! minutes). Then it shows the verdict (Looks good, Comments, Changes needed) with how many findings are open, the
//! summary, and the findings by file, worst first: each with its severity, title and lines. A click opens the
//! finding's lines and unfolds why it is wrong, the fix and the lines to put in their place, with Apply fix in the
//! editor (one edit, so one undo), Ask the agent to fix it, and Dismiss (Open again once dismissed). The open
//! findings are in the Problems view too, under Code Review. The driver's side is `ide_review.rs`.

use std::collections::HashSet;

use floem::IntoView;
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use serde_json::{Value, json};

use crate::chat_bridge;
use crate::colors::Colors;
use crate::commands::{self, command};
use crate::icons::icon;
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, Theme, action, bold, button, quick, toast};

/// Whether the view is in the window.
pub const READY: bool = true;

/// The commands: a review started (of what the view has chosen), and the one running stopped.
pub const START: &str = "codeArena.review.start";
pub const STOP: &str = "codeArena.review.stop";

/// What the view says when a fix's lines are no longer in the file as the reviewer saw them.
pub const MISFIT: &str = "The fix no longer fits the file: the lines it replaces have changed since the review.";

/// A finding as the view shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finding {
    pub index: usize,
    pub path: String,
    pub line: usize,
    pub end_line: Option<usize>,
    pub severity: String,
    pub title: String,
    pub why: String,
    /// How it could be used and how sure that is: of a review for security.
    pub attack: Option<String>,
    pub confidence: Option<String>,
    pub fix: String,
    /// The lines it replaces, and those it puts in their place.
    pub replacement: Option<(String, String)>,
    /// open, dismissed or fixed.
    pub state: String,
}

/// The review as the driver last said it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub run: u64,
    /// idle, running, done, stopped or failed.
    pub status: String,
    pub base: Option<String>,
    /// It looks for security faults alone.
    pub security: bool,
    /// The model that reads (none: a driver that does not say it, or no review yet).
    pub model: Option<String>,
    pub default_base: Option<String>,
    pub branch: Option<String>,
    pub verdict: String,
    pub summary: String,
    pub findings: Vec<Finding>,
    pub open: usize,
    pub total: usize,
    pub error: Option<String>,
}

fn text(v: &Value) -> String {
    v.as_str().map(str::trim).unwrap_or("").to_string()
}

fn some_text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

impl Shown {
    /// The review in a `review` message.
    pub fn of(m: &Value) -> Shown {
        let findings = m["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, f)| Finding {
                index: f["index"].as_u64().map(|i| i as usize).unwrap_or(i),
                path: text(&f["path"]),
                line: f["line"].as_u64().unwrap_or(1).max(1) as usize,
                end_line: f["end_line"].as_u64().map(|e| e as usize),
                severity: text(&f["severity"]),
                title: text(&f["title"]),
                why: text(&f["why"]),
                attack: some_text(&f["attack"]),
                confidence: some_text(&f["confidence"]),
                fix: text(&f["fix"]),
                replacement: f["replacement"].as_object().map(|r| {
                    let at = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    (at("old"), at("new"))
                }),
                state: some_text(&f["state"]).unwrap_or_else(|| "open".into()),
            })
            .collect();
        Shown {
            run: m["run"].as_u64().unwrap_or(0),
            status: some_text(&m["status"]).unwrap_or_else(|| "idle".into()),
            base: some_text(&m["base"]),
            security: m["focus"] == "security",
            model: some_text(&m["model"]),
            default_base: some_text(&m["default_base"]),
            branch: some_text(&m["branch"]),
            verdict: text(&m["verdict"]),
            summary: text(&m["summary"]),
            findings,
            open: m["open"].as_u64().unwrap_or(0) as usize,
            total: m["total"].as_u64().unwrap_or(0) as usize,
            error: some_text(&m["error"]),
        }
    }
}

/// The verdict in words, its codicon and its colour.
pub fn verdict_of(verdict: &str, c: &Colors) -> (&'static str, &'static str, Color) {
    match verdict {
        "good" => ("Looks good", "pass-filled", c.ok),
        "changes" => ("Changes needed", "error", c.problem_error),
        _ => ("Comments", "comment-discussion", c.problem_info),
    }
}

/// A severity's codicon and colour.
fn severity_of(severity: &str, c: &Colors) -> (&'static str, Color) {
    match severity {
        "error" => ("error", c.problem_error),
        "warning" => ("warning", c.warning),
        _ => ("info", c.problem_info),
    }
}

/// "N of M open".
pub fn open_words(open: usize, total: usize) -> String {
    format!("{open} of {total} open")
}

/// A finding's lines: "Ln 12" or "Ln 12–14".
pub fn lines_words(f: &Finding) -> String {
    match f.end_line.filter(|e| *e > f.line) {
        Some(e) => format!("Ln {}\u{2013}{e}", f.line),
        None => format!("Ln {}", f.line),
    }
}

/// What asks the agent to fix a finding.
pub fn ask_words(f: &Finding) -> String {
    let lines = match f.end_line.filter(|e| *e > f.line) {
        Some(e) => format!("{}-{e}", f.line),
        None => f.line.to_string(),
    };
    let mut w = format!("Fix this finding of the code review:\n- @{}:{lines} {}: {}", f.path, f.severity, f.title);
    if !f.why.is_empty() {
        w.push_str(&format!("\n\nWhy: {}", f.why));
    }
    if let Some(attack) = &f.attack {
        w.push_str(&format!("\n\nHow it could be used: {attack}"));
    }
    if !f.fix.is_empty() {
        w.push_str(&format!("\n\nThe fix: {}", f.fix));
    }
    w
}

/// A file's text with a fix put in: `old` found where it is nearest `line` (from 1), and `new` in its place, the
/// file's own line ends kept. None: `old` is no longer in the file.
pub fn applied(text: &str, old: &str, new: &str, line: usize) -> Option<String> {
    let crlf = text.contains("\r\n");
    let (old, new) = if crlf {
        (old.replace("\r\n", "\n").replace('\n', "\r\n"), new.replace("\r\n", "\n").replace('\n', "\r\n"))
    } else {
        (old.replace("\r\n", "\n"), new.replace("\r\n", "\n"))
    };
    if old.is_empty() {
        return None;
    }
    let line_of = |at: usize| text[..at].matches('\n').count() + 1;
    let at = text.match_indices(old.as_str()).map(|(i, _)| i).min_by_key(|i| line_of(*i).abs_diff(line))?;
    Some(format!("{}{new}{}", &text[..at], &text[at + old.len()..]))
}

/// A row of the findings: a file with its count, or a finding.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    File(String, usize),
    Finding(Box<Finding>),
}

/// The findings under their files, in the order the driver gave them (by file, the worst first).
pub fn rows_of(findings: &[Finding]) -> Vec<Row> {
    let mut rows = Vec::new();
    for f in findings {
        if !matches!(rows.last(), Some(Row::File(p, _)) if *p == f.path)
            && !rows.iter().any(|r| matches!(r, Row::Finding(g) if g.path == f.path))
        {
            let n = findings.iter().filter(|g| g.path == f.path).count();
            rows.push(Row::File(f.path.clone(), n));
        }
        rows.push(Row::Finding(Box::new(f.clone())));
    }
    rows
}

/// What the list knows a row by: another key draws it again.
fn key(r: &Row) -> String {
    format!("{r:?}")
}

/// The view's state in a window.
#[derive(Clone, Copy)]
pub struct ReviewState {
    pub shown: RwSignal<Shown>,
    pub steps: RwSignal<Vec<String>>,
    /// The branch scope chosen (false: the changes not yet committed).
    pub over: RwSignal<bool>,
    /// The base the person picked (none: the default one).
    pub picked: RwSignal<Option<String>>,
    /// The model the person picked to review (none: the settings').
    pub reader: RwSignal<Option<String>>,
    /// Security faults alone are looked for.
    pub security: RwSignal<bool>,
    /// The findings unfolded, by index.
    pub unfolded: RwSignal<HashSet<usize>>,
    /// The folder and branch the review was last asked for.
    asked: RwSignal<(String, String)>,
    /// The bases were asked for, to pick one.
    picking: RwSignal<bool>,
    /// A fix waiting for its file to open: the finding's index.
    pending: RwSignal<Option<Finding>>,
}

impl crate::ext::State for ReviewState {
    fn new(ui: Ui) -> Self {
        ReviewState {
            shown: ui.scope.create_rw_signal(Shown { status: "idle".into(), ..Shown::default() }),
            steps: ui.scope.create_rw_signal(Vec::new()),
            over: ui.scope.create_rw_signal(false),
            picked: ui.scope.create_rw_signal(None),
            reader: ui.scope.create_rw_signal(None),
            security: ui.scope.create_rw_signal(false),
            unfolded: ui.scope.create_rw_signal(HashSet::new()),
            asked: ui.scope.create_rw_signal((String::new(), String::new())),
            picking: ui.scope.create_rw_signal(false),
            pending: ui.scope.create_rw_signal(None),
        }
    }
}

pub fn state(ui: Ui) -> ReviewState {
    ui.state::<ReviewState>()
}

/// The base a branch review is over: the one picked, else the folder's default.
fn base_of(st: ReviewState) -> Option<String> {
    st.picked.get_untracked().or_else(|| st.shown.with_untracked(|s| s.default_base.clone()))
}

/// A review started of what the view has chosen.
pub fn start(ui: Ui, send: &Send) {
    let st = state(ui);
    if st.shown.with_untracked(|s| s.status == "running") {
        return;
    }
    let base = if st.over.get_untracked() {
        match base_of(st) {
            Some(b) => Some(b),
            None => {
                toast::info(ui, "Pick the branch to review this branch over.");
                return;
            }
        }
    } else {
        None
    };
    let mut m = json!({"type": "review_start", "base": base});
    if let Some(model) = st.reader.get_untracked() {
        m["model"] = json!(model);
    }
    if st.security.get_untracked() {
        m["focus"] = json!("security");
    }
    send(m);
}

fn stop(_ui: Ui, send: &Send) {
    send(json!({"type": "review_stop"}));
}

fn set_state(send: &Send, f: &Finding, state: &str) {
    send(json!({"type": "review_finding", "index": f.index, "state": state}));
}

/// The fix put in the file, which is open: one edit, so one undo.
fn apply_now(ui: Ui, send: &Send, f: &Finding) -> bool {
    let (Some(tab), Some((old, new))) = (ui.tab(&f.path), f.replacement.as_ref()) else { return false };
    match applied(&tab.text(), old, new, f.line) {
        Some(text) => {
            ui.edit_to(&tab, &text);
            set_state(send, f, "fixed");
            crate::quick_modes::open_at(ui, send, &f.path, f.line, 1);
        }
        None => {
            toast::warning(ui, MISFIT);
        }
    }
    true
}

/// Apply fix in the Editor: at once when the file is open, else once it is.
fn apply(ui: Ui, send: &Send, f: &Finding) {
    if !apply_now(ui, send, f) {
        state(ui).pending.set(Some(f.clone()));
        crate::quick_modes::open_at(ui, send, &f.path, f.line, 1);
    }
}

fn ask(ui: Ui, send: &Send, f: &Finding) {
    chat_bridge::ask_now(ui, send, &ask_words(f));
    ui.reveal(View::Agent);
}

/// The bases offered, to pick the one a branch review is over.
fn pick_base(ui: Ui, m: &Value) {
    let st = state(ui);
    let branch = some_text(&m["branch"]);
    let current = base_of(st);
    let items: Vec<quick::Item> = m["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|b| Some(*b) != branch.as_deref())
        .map(|b| {
            let it = quick::item(b, b).icon(if b.contains('/') { "cloud" } else { "git-branch" });
            if Some(b) == current.as_deref() { it.description("current base") } else { it }
        })
        .collect();
    let mut p =
        quick::pick("Review This Branch Over").placeholder("Select a branch to compare this branch with").items(items);
    if let Some(c) = &current {
        p = p.active(c);
    }
    p.open(ui, move |it| {
        if let Some(it) = it {
            st.picked.set(Some(it.id));
            st.over.set(true);
        }
    });
}

/// What the reader is called while the person has picked none.
const DEFAULT_READER: &str = "the default model";

/// The models offered to read the changes, the settings' own choice first.
fn readers(models: &[String], picked: Option<&str>) -> Vec<quick::Item> {
    let mark = |it: quick::Item, on: bool| if on { it.icon("check") } else { it.icon("blank") };
    let default = quick::item("", "Default").description("the review route of agent.routes, else the chat's model");
    std::iter::once(mark(default, picked.is_none()))
        .chain(models.iter().map(|m| mark(quick::item(m, m), picked == Some(m.as_str()))))
        .collect()
}

/// The model that reviews, picked from those the session has.
fn pick_reader(ui: Ui) {
    let st = state(ui);
    let picked = st.reader.get_untracked();
    let items = ui.models.with_untracked(|all| readers(all, picked.as_deref()));
    quick::pick("Review With")
        .placeholder("Select the model that reads the changes")
        .items(items)
        .active(picked.as_deref().unwrap_or(""))
        .open(ui, move |it| {
            if let Some(it) = it {
                st.reader.set(Some(it.id).filter(|m| !m.is_empty()));
            }
        });
}

/// What a review looks for, in the view's words.
fn looks_for(security: bool) -> &'static str {
    if security { "security faults only" } else { "anything wrong" }
}

/// What the review looks for, picked.
fn pick_focus(ui: Ui) {
    let st = state(ui);
    let now = st.security.get_untracked();
    let item = |id: &str, words: &str, on: bool, what: &str| {
        quick::item(id, words).icon(if on { "check" } else { "blank" }).description(what)
    };
    let items = vec![
        item("all", "Anything Wrong", !now, "bugs, risky changes and security faults"),
        item("security", "Security Faults Only", now, "how each could be used, and how sure; a review, not a scan"),
    ];
    quick::pick("Look For").placeholder("Select what the review looks for").items(items).open(ui, move |it| {
        if let Some(it) = it {
            st.security.set(it.id == "security");
        }
    });
}

/// The review asked for again when the folder or its branch is another (or at first).
fn ask_again(ui: Ui, send: &Send) {
    let st = state(ui);
    let now = (ui.folder.get_untracked(), ui.branch.get_untracked());
    if now.0.is_empty() || st.asked.with_untracked(|a| *a == now) {
        return;
    }
    // Another folder: what was shown of the one before goes, its base too.
    if st.asked.with_untracked(|a| a.0 != now.0) {
        st.picked.set(None);
        if st.shown.with_untracked(|s| s.status != "idle" || s.default_base.is_some()) {
            st.shown.set(Shown { status: "idle".into(), ..Shown::default() });
        }
        if st.steps.with_untracked(|s| !s.is_empty()) {
            st.steps.set(Vec::new());
        }
    }
    st.asked.set(now);
    send(json!({"type": "review_get"}));
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    commands::add(command(START, "Code Arena", "Review the Changes", |ui, send| {
        ui.reveal(View::Review);
        start(ui, send);
    }));
    commands::add(command(STOP, "Code Arena", "Stop the Review", stop));
    crate::ext::after("review", |ui, m, send| match m["type"].as_str() {
        Some("state") => ask_again(ui, send),
        Some("file") => {
            let st = state(ui);
            let waiting =
                st.pending.with_untracked(|p| p.as_ref().is_some_and(|f| m["path"].as_str() == Some(&f.path)));
            if waiting && let Some(f) = st.pending.get_untracked() {
                st.pending.set(None);
                apply_now(ui, send, &f);
            }
        }
        _ => {}
    });
}

/// The session's messages that are this part's, taken in.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str() {
        Some("review") => {
            let mut shown = Shown::of(m);
            // A reply said without the branches known keeps those known before.
            st.shown.with_untracked(|s| {
                if shown.default_base.is_none() && shown.branch.is_none() {
                    shown.default_base.clone_from(&s.default_base);
                    shown.branch.clone_from(&s.branch);
                }
            });
            let steps: Vec<String> =
                m["steps"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            if st.shown.with_untracked(|s| s.run != shown.run) && !st.unfolded.with_untracked(HashSet::is_empty) {
                st.unfolded.set(HashSet::new());
            }
            if st.shown.with_untracked(|s| *s != shown) {
                st.shown.set(shown);
            }
            if st.steps.with_untracked(|s| *s != steps) {
                st.steps.set(steps);
            }
        }
        Some("review_step") => {
            if st.shown.with_untracked(|s| Some(s.run) == m["run"].as_u64()) {
                let t = text(&m["text"]);
                st.steps.update(|s| {
                    if s.len() >= 10 {
                        s.remove(0);
                    }
                    s.push(t);
                });
            }
        }
        Some("review_bases") if st.picking.get_untracked() => {
            st.picking.set(false);
            pick_base(ui, m);
        }
        _ => {}
    }
    false
}

/// The actions in its title: Review again, or Stop while one runs.
pub fn actions(ui: Ui, send: Send) -> Option<floem::AnyView> {
    let (t, st) = (ui.colors, state(ui));
    let running = create_memo(move |_| st.shown.with(|s| s.status == "running"));
    Some(
        dyn_container(
            move || running.get(),
            move |r| {
                let send = send.clone();
                if r {
                    action(t, "debug-stop", move || stop(ui, &send)).into_any()
                } else {
                    action(t, "refresh", move || start(ui, &send)).into_any()
                }
            },
        )
        .into_any(),
    )
}

/// Wrapped words in a colour of the theme's.
fn words(t: Theme, w: String, colour: fn(&Colors) -> Color) -> impl IntoView {
    label(move || w.clone()).style(move |s| {
        s.font_size(12.0)
            .line_height(1.4)
            .color(colour(&t.get()))
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .max_width_full()
    })
}

/// The view's own content.
pub fn view(ui: Ui, send: Send) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    let phase = create_memo(move |_| st.shown.with(|s| s.status.clone()));
    let (a, b) = (send.clone(), send.clone());
    let body = dyn_container(
        move || phase.get(),
        move |p| match p.as_str() {
            "running" => running(ui).into_any(),
            "done" => done(ui, a.clone()).into_any(),
            "failed" => {
                let e = st.shown.with_untracked(|s| s.error.clone()).unwrap_or_else(|| "The review failed.".into());
                container(words(t, e, |c| c.error)).style(|s| s.padding_horiz(20.0).padding_vert(6.0)).into_any()
            }
            "stopped" => container(words(t, "The review was stopped.".into(), |c| c.desc))
                .style(|s| s.padding_horiz(20.0).padding_vert(6.0))
                .into_any(),
            _ => empty().into_any(),
        },
    )
    .style(|s| s.width_full());
    scroll(v_stack((scope(ui, b), body)).style(|s| s.width_full().padding_bottom(10.0)))
        .style(move |s| s.size_full().min_height(0.0).color(t.get().side_fg))
        .into_any()
}

/// A choice of what is reviewed, as a radio.
fn radio(
    t: Theme,
    on: impl Fn() -> bool + 'static,
    words: impl IntoView + 'static,
    pick: impl Fn() + 'static,
) -> impl IntoView {
    let on = std::rc::Rc::new(on);
    let off = on.clone();
    h_stack((
        icon("circle-large", 14.0).style(move |s| s.flex_shrink(0.0_f32).apply_if(off(), |s| s.hide())),
        icon("circle-large-filled", 14.0)
            .style(move |s| s.flex_shrink(0.0_f32).color(t.get().link).apply_if(!on(), |s| s.hide())),
        words,
    ))
    .on_click_stop(move |_| pick())
    .style(move |s| s.gap(6.0).items_center().padding_vert(2.0).cursor(CursorStyle::Pointer).min_width(0.0))
}

/// What is reviewed, and the button.
fn scope(ui: Ui, send: Send) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let changes = radio(
        t,
        move || !st.over.get(),
        label(|| "The changes not yet committed").style(|s| s.font_size(13.0)),
        move || st.over.set(false),
    );
    let base_send = send.clone();
    let base = label(move || {
        let b = st.picked.get().or_else(|| st.shown.with(|s| s.default_base.clone()));
        b.unwrap_or_else(|| "pick a branch".into())
    })
    .on_click_stop(move |_| {
        st.picking.set(true);
        base_send(json!({"type": "review_bases"}));
    })
    .style(move |s| s.font_size(13.0).color(t.get().link).cursor(CursorStyle::Pointer));
    let branch = radio(
        t,
        move || st.over.get(),
        h_stack((label(|| "This branch over").style(|s| s.font_size(13.0)), base)).style(|s| s.gap(4.0)),
        move || st.over.set(true),
    );
    let reader = label(move || st.reader.get().unwrap_or_else(|| DEFAULT_READER.into()))
        .on_click_stop(move |_| pick_reader(ui))
        .style(move |s| {
            s.font_size(13.0)
                .color(t.get().link)
                .cursor(CursorStyle::Pointer)
                .text_ellipsis()
                .min_width(0.0)
                .flex_shrink(1.0_f32)
        });
    let with = h_stack((label(|| "Read by").style(|s| s.font_size(13.0).flex_shrink(0.0_f32)), reader))
        .style(|s| s.gap(4.0).items_center().padding_vert(2.0).min_width(0.0).max_width_full());
    let focus = label(move || looks_for(st.security.get()))
        .on_click_stop(move |_| pick_focus(ui))
        .style(move |s| s.font_size(13.0).color(t.get().link).cursor(CursorStyle::Pointer));
    let focus = h_stack((label(|| "Look for").style(|s| s.font_size(13.0).flex_shrink(0.0_f32)), focus))
        .style(|s| s.gap(4.0).items_center().padding_vert(2.0));
    let phase = create_memo(move |_| st.shown.with(|s| s.status.clone()));
    let button_row = dyn_container(
        move || phase.get(),
        move |p| {
            let send = send.clone();
            match p.as_str() {
                "running" => button(t, "Stop", false, move || stop(ui, &send)).into_any(),
                "idle" => button(t, "Review", true, move || start(ui, &send)).into_any(),
                _ => button(t, "Review again", true, move || start(ui, &send)).into_any(),
            }
        },
    )
    .style(|s| s.margin_top(6.0));
    v_stack((changes, branch, with, focus, button_row))
        .style(|s| s.gap(2.0).padding_horiz(20.0).padding_vert(8.0).width_full())
}

/// What runs, and by which model where the driver says it.
fn running_words(s: &Shown) -> String {
    let what = match &s.base {
        Some(b) => format!("this branch over {b}"),
        None => "the changes not yet committed".to_string(),
    };
    let by = s.model.as_ref().map(|m| format!(" with {m}")).unwrap_or_default();
    let of = if s.security { " for security faults" } else { "" };
    format!("Reviewing {what}{of}{by}\u{2026}")
}

/// While it runs: "Reviewing…" and its last steps.
fn running(ui: Ui) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let what = create_memo(move |_| st.shown.with(running_words));
    let head = h_stack((
        icon("loading", 16.0).style(move |s| s.color(t.get().progress).flex_shrink(0.0_f32)),
        label(move || what.get()).style(|s| s.font_size(13.0).text_overflow(TextOverflow::Wrap).min_width(0.0)),
    ))
    .style(|s| s.gap(6.0).items_center());
    let steps = dyn_stack(
        move || st.steps.get().into_iter().enumerate().collect::<Vec<_>>(),
        |(i, s)| format!("{i}:{s}"),
        move |(_, s)| {
            label(move || s.clone()).style(move |st| {
                st.font_size(12.0)
                    .font_family(MONO_FONT.to_string())
                    .color(t.get().desc)
                    .text_ellipsis()
                    .min_width(0.0)
                    .max_width_full()
            })
        },
    )
    .style(|s| s.flex_col().gap(2.0).padding_left(22.0).width_full());
    v_stack((head, steps)).style(|s| s.gap(6.0).padding_horiz(20.0).padding_vert(6.0).width_full())
}

/// A review done: the verdict, the summary, the findings by file.
fn done(ui: Ui, send: Send) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let verdict = create_memo(move |_| st.shown.with(|s| (s.verdict.clone(), s.open, s.total)));
    let head = dyn_container(
        move || verdict.get(),
        move |(v, open, total)| {
            let (words_of, name, _) = verdict_of(&v, &t.get_untracked());
            let count = if total > 0 { open_words(open, total) } else { String::new() };
            h_stack((
                icon(name, 16.0).style(move |s| s.color(verdict_of(&v, &t.get()).2).flex_shrink(0.0_f32)),
                label(move || words_of).style(move |s| bold(s).font_size(13.0).color(t.get().fg)),
                label(move || count.clone()).style(move |s| s.font_size(12.0).color(t.get().desc)),
            ))
            .style(|s| s.gap(6.0).items_center())
            .into_any()
        },
    );
    let summary = label(move || st.shown.with(|s| s.summary.clone())).style(move |s| {
        let none = st.shown.with(|s| s.summary.is_empty());
        s.font_size(12.0)
            .line_height(1.4)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .apply_if(none, |s| s.hide())
    });
    let rows = dyn_stack(
        move || st.shown.with(|s| rows_of(&s.findings)),
        key,
        move |r| match r {
            Row::File(path, n) => file_row(ui, path, n).into_any(),
            Row::Finding(f) => finding_row(ui, send.clone(), *f).into_any(),
        },
    )
    .style(|s| s.flex_col().width_full().margin_top(6.0));
    v_stack((v_stack((head, summary)).style(|s| s.gap(6.0).padding_horiz(20.0).padding_vert(4.0).width_full()), rows))
        .style(|s| s.width_full())
}

/// A file's row: its name, its folder dimmed, its count.
fn file_row(ui: Ui, path: String, n: usize) -> impl IntoView {
    let t = ui.colors;
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), path.clone()),
    };
    h_stack((
        icon("file", 16.0).style(|s| s.flex_shrink(0.0_f32)),
        label(move || name.clone()).style(|s| s.font_size(13.0).flex_shrink(0.0_f32)),
        label(move || dir.clone())
            .style(move |s| s.font_size(12.0).color(t.get().desc).text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)),
        label(move || n.to_string()).style(move |s| {
            let c = t.get();
            s.font_size(11.0)
                .padding_horiz(6.0)
                .border_radius(crate::PILL)
                .background(c.widget_border)
                .color(c.fg)
                .margin_left(4.0)
        }),
    ))
    .style(|s| {
        s.gap(6.0)
            .items_center()
            .height(crate::widgets::look::ROW)
            .padding_left(12.0)
            .padding_right(12.0)
            .width_full()
            .min_width(0.0)
    })
}

/// A finding's row, and what it unfolds.
fn finding_row(ui: Ui, send: Send, f: Finding) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let index = f.index;
    let open = create_memo(move |_| st.unfolded.with(|u| u.contains(&index)));
    let gone = f.state != "open";
    let (sev, title, place) = (f.severity.clone(), f.title.clone(), lines_words(&f));
    let state_word = match f.state.as_str() {
        "dismissed" => "Dismissed",
        "fixed" => "Fixed",
        _ => "",
    };
    let (go, go_send) = (f.clone(), send.clone());
    let line = h_stack((
        container(icon("chevron-right", 16.0).style(move |s| s.apply_if(open.get(), |s| s.hide())))
            .style(|s| s.flex_shrink(0.0_f32)),
        container(icon("chevron-down", 16.0))
            .style(move |s| s.flex_shrink(0.0_f32).apply_if(!open.get(), |s| s.hide())),
        icon(severity_of(&sev, &t.get_untracked()).0, 16.0)
            .style(move |s| s.color(severity_of(&sev, &t.get()).1).flex_shrink(0.0_f32)),
        label(move || title.clone()).style(|s| s.font_size(13.0).text_ellipsis().min_width(40.0).flex_shrink(1.0_f32)),
        label(move || place.clone()).style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
        label(move || state_word).style(move |s| {
            s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32).apply_if(state_word.is_empty(), |s| s.hide())
        }),
    ))
    .on_click_stop(move |_| {
        let unfold = !st.unfolded.with_untracked(|u| u.contains(&index));
        st.unfolded.update(|u| {
            if unfold {
                u.insert(index);
            } else {
                u.remove(&index);
            }
        });
        if unfold {
            crate::quick_modes::open_at(ui, &go_send, &go.path, go.line, 1);
        }
    })
    .style(move |s| {
        s.gap(4.0)
            .items_center()
            .height(crate::widgets::look::ROW)
            .padding_left(22.0)
            .padding_right(12.0)
            .width_full()
            .min_width(0.0)
            .cursor(CursorStyle::Pointer)
            .apply_if(gone, |s| s.color(t.get().desc))
            .hover(|s| s.background(t.get().list_hover))
    });
    let detail = dyn_container(
        move || open.get(),
        move |o| if o { details(ui, send.clone(), f.clone()).into_any() } else { empty().into_any() },
    )
    .style(|s| s.width_full());
    v_stack((line, detail)).style(|s| s.width_full())
}

/// A finding unfolded: why, the fix, the lines it puts in, and what to do with it.
fn details(ui: Ui, send: Send, f: Finding) -> impl IntoView {
    let t = ui.colors;
    let why = (!f.why.is_empty()).then(|| words(t, f.why.clone(), |c| c.fg));
    let attack = f.attack.as_ref().map(|a| words(t, format!("How it could be used: {a}"), |c| c.fg));
    let sure = f.confidence.as_ref().map(|c| words(t, format!("How sure: {c}"), |c| c.desc));
    let fix = (!f.fix.is_empty()).then(|| words(t, format!("Fix: {}", f.fix), |c| c.desc));
    let code = f.replacement.as_ref().map(|(old, new)| {
        let lines: Vec<(bool, String)> = old
            .lines()
            .map(|l| (false, format!("- {l}")))
            .chain(new.lines().map(|l| (true, format!("+ {l}"))))
            .collect();
        v_stack_from(t, lines)
    });
    let mut buttons: Vec<floem::AnyView> = Vec::new();
    if f.state == "open" {
        if f.replacement.is_some() {
            let (s, g) = (send.clone(), f.clone());
            buttons.push(button(t, "Apply fix in the editor", true, move || apply(ui, &s, &g)).into_any());
        }
        let (s, g) = (send.clone(), f.clone());
        buttons.push(button(t, "Ask the agent to fix it", f.replacement.is_none(), move || ask(ui, &s, &g)).into_any());
        let (s, g) = (send.clone(), f.clone());
        buttons.push(button(t, "Dismiss", false, move || set_state(&s, &g, "dismissed")).into_any());
    } else {
        let (s, g) = (send.clone(), f.clone());
        buttons.push(button(t, "Open again", false, move || set_state(&s, &g, "open")).into_any());
    }
    let bar = h_stack_from(buttons);
    let mut parts: Vec<floem::AnyView> = Vec::new();
    parts.extend(why.map(IntoView::into_any));
    parts.extend(attack.map(IntoView::into_any));
    parts.extend(sure.map(IntoView::into_any));
    parts.extend(fix.map(IntoView::into_any));
    parts.extend(code.map(IntoView::into_any));
    parts.push(bar.into_any());
    floem::views::stack_from_iter(parts).style(|s| {
        s.flex_col().gap(6.0).padding_left(46.0).padding_right(12.0).padding_vert(4.0).width_full().min_width(0.0)
    })
}

/// The replacement's lines: those it takes out and those it puts in, coloured as a diff's.
fn v_stack_from(t: Theme, lines: Vec<(bool, String)>) -> impl IntoView {
    floem::views::stack_from_iter(lines.into_iter().map(move |(added, l)| {
        label(move || l.clone()).style(move |s| {
            let c = t.get();
            s.font_size(12.0)
                .font_family(MONO_FONT.to_string())
                .padding_horiz(6.0)
                .width_full()
                .min_width(0.0)
                .text_ellipsis()
                .background(if added { c.diff_added_text } else { c.diff_removed_text })
        })
    }))
    .style(move |s| {
        let c = t.get();
        s.flex_col()
            .width_full()
            .min_width(0.0)
            .border(1.0)
            .border_color(c.widget_border)
            .border_radius(crate::widgets::look::R_LG)
            .background(c.widget)
    })
}

fn h_stack_from(parts: Vec<floem::AnyView>) -> impl IntoView {
    floem::views::stack_from_iter(parts).style(|s| {
        s.flex_row().gap(6.0).row_gap(6.0).flex_wrap(floem::style::FlexWrap::Wrap).min_width(0.0).max_width_full()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(i: usize, path: &str, line: usize) -> Finding {
        Finding {
            index: i,
            path: path.into(),
            line,
            severity: "warning".into(),
            title: "T".into(),
            state: "open".into(),
            ..Finding::default()
        }
    }

    #[test]
    fn a_fix_is_put_where_its_lines_are_nearest_and_refused_when_they_are_gone() {
        let text = "let a = 1;\nlet b = 2;\nlet a = 1;\n";
        assert_eq!(
            applied(text, "let a = 1;", "let a = 3;", 3).as_deref(),
            Some("let a = 1;\nlet b = 2;\nlet a = 3;\n")
        );
        assert_eq!(
            applied(text, "let a = 1;", "let a = 3;", 1).as_deref(),
            Some("let a = 3;\nlet b = 2;\nlet a = 1;\n")
        );
        assert_eq!(applied(text, "let c = 1;", "x", 1), None);
        assert_eq!(applied(text, "", "x", 1), None);
        // The file's own line ends are kept.
        assert_eq!(applied("a\r\nb\r\n", "a\nb", "a\nc", 1).as_deref(), Some("a\r\nc\r\n"));
    }

    #[test]
    fn findings_are_listed_under_their_files() {
        let f = [finding(0, "b.rs", 2), finding(1, "b.rs", 9), finding(2, "a.rs", 4)];
        let rows = rows_of(&f);
        let heads: Vec<(String, usize)> =
            rows.iter().filter_map(|r| if let Row::File(p, n) = r { Some((p.clone(), *n)) } else { None }).collect();
        assert_eq!(heads, [("b.rs".to_string(), 2), ("a.rs".to_string(), 1)]);
        assert_eq!(rows.len(), 5);
    }

    #[test]
    fn a_review_message_is_read_with_its_findings() {
        let m = json!({"type": "review", "run": 2, "status": "done", "base": null, "default_base": "main",
            "verdict": "changes", "summary": "One bug.", "open": 1, "total": 1,
            "findings": [{"index": 0, "path": "src/a.rs", "line": 4, "end_line": 6, "severity": "error",
                "title": "Panics", "why": "It unwraps.", "fix": "Match it.",
                "replacement": {"old": "x.unwrap()", "new": "x?"}, "state": "open"}]});
        let s = Shown::of(&m);
        assert_eq!((s.run, s.status.as_str(), s.default_base.as_deref(), s.open), (2, "done", Some("main"), 1));
        let f = &s.findings[0];
        assert_eq!(f.replacement, Some(("x.unwrap()".into(), "x?".into())));
        assert_eq!(lines_words(f), "Ln 4\u{2013}6");
        assert!(ask_words(f).starts_with("Fix this finding of the code review:\n- @src/a.rs:4-6 error: Panics"));
        assert_eq!(open_words(1, 3), "1 of 3 open");
        assert_eq!(Shown::of(&json!({})).status, "idle");
        assert_eq!(running_words(&s), "Reviewing the changes not yet committed\u{2026}");
        let by = Shown::of(&json!({"base": "main", "model": "wise"}));
        assert_eq!(running_words(&by), "Reviewing this branch over main with wise\u{2026}");
    }

    #[test]
    fn a_security_finding_is_read_with_how_it_could_be_used_and_how_sure_it_is() {
        let s = Shown::of(&json!({"focus": "security", "findings": [{"path": "a.rs", "line": 4, "severity": "error",
            "title": "Runs it", "attack": "Anybody.", "confidence": "high"}]}));
        assert_eq!(running_words(&s), "Reviewing the changes not yet committed for security faults\u{2026}");
        assert_eq!(s.findings[0].confidence.as_deref(), Some("high"));
        assert!(ask_words(&s.findings[0]).ends_with("How it could be used: Anybody."));
    }

    #[test]
    fn the_model_picked_goes_with_the_review_and_none_is_the_settings() {
        let ui = Ui::new();
        let sent: std::rc::Rc<std::cell::RefCell<Vec<Value>>> = Default::default();
        let kept = sent.clone();
        let send: Send = std::rc::Rc::new(move |m| kept.borrow_mut().push(m));
        start(ui, &send);
        state(ui).reader.set(Some("wise".into()));
        start(ui, &send);
        assert_eq!(sent.borrow()[0], json!({"type": "review_start", "base": null}));
        assert_eq!(sent.borrow()[1], json!({"type": "review_start", "base": null, "model": "wise"}));
        state(ui).reader.set(None);
        state(ui).security.set(true);
        start(ui, &send);
        assert_eq!(sent.borrow()[2], json!({"type": "review_start", "base": null, "focus": "security"}));
        let ids: Vec<String> = readers(&["a".into(), "b".into()], Some("b")).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["", "a", "b"]);
    }
}
