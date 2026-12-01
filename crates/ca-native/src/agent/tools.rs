//! A step's calls, as `codeArena.chat.toolCalls` says (`calls::Mode`). Collapsed (the default), they are one line
//! under the step's words: what they did in the web's words ("Ran 3 commands, read 4 files, edited cart.rs · 1
//! failed"), or one call's own line ("Ran cargo test · exit 1 · 12.4s"), the call that runs live ("Running cargo
//! test · 12s"), a chip for each file its edits changed (it opens the compare) and a terminal icon to the Commands
//! list of the Tasks view; under it the calls that failed or were not allowed, pinned as their heads. Steps of calls
//! only right after it join it, so a run of them is one line. Opened (a click, Enter or Space), the line shows each
//! call's card. Expanded, the lines are open; hidden, none is drawn but the failures, and a line under the turn opens
//! the Commands list. A call that waits for the person is drawn by itself, under its question, in every mode.
//!
//! A card is drawn as VS Code's chat draws a tool's run: its tool's icon, its title and main argument, and where it
//! stands ("Waiting for you", "Running" with its seconds and a bar, "Not allowed", "Failed", "Interrupted", or its
//! count and time). Opened, it says what it was asked with and what it gave; a read or an edit has a chip of its file
//! under it, an edit its diff. What is open is kept in the step's signals (`Answer::open`, `Answer::cards`), so it is
//! as it was left when the step is let go and drawn again. What each says is worked out in `calls.rs`.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use floem::AnyView;
use floem::IntoView;
use floem::reactive::{Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{
    Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, v_stack, v_stack_from_iter,
};
use serde_json::Value;

use super::calls::{self, Chip, Group, Mode, Shown, State};
use crate::icons::icon;
use crate::model::{Answer, Item, Kind, Progress, Tool};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, bold, caps};

/// After how long a call that says nothing of its progress shows a bar that moves.
const BAR_AFTER: Duration = Duration::from_millis(1500);

/// The most lines of a result's places or rows drawn.
const MOST_ROWS: usize = 200;

/// Expand Tool Calls, Collapse Tool Calls: the chat's lines of calls all opened or all closed, until the setting
/// changes.
pub const EXPAND: &str = "codeArena.chat.expandToolCalls";
pub const COLLAPSE: &str = "codeArena.chat.collapseToolCalls";

/// How the chat shows its calls in a window: `codeArena.chat.toolCalls`, or what Expand or Collapse Tool Calls chose
/// since that setting was last what it is.
#[derive(Clone, Copy)]
pub(crate) struct Showing {
    setting: Memo<Value>,
    chosen: RwSignal<Option<(Mode, Value)>>,
    mode: Memo<Mode>,
}

impl crate::ext::State for Showing {
    fn new(ui: Ui) -> Showing {
        let setting = crate::settings::memo(ui, "codeArena.chat.toolCalls", || None);
        let chosen = ui.scope.create_rw_signal(None::<(Mode, Value)>);
        let mode = ui.scope.create_memo(move |_| {
            let now = setting.get();
            match chosen.get() {
                Some((m, at)) if at == now => m,
                _ => Mode::of(&now),
            }
        });
        Showing { setting, chosen, mode }
    }
}

/// How the chat shows its calls now (followed).
pub(crate) fn mode(ui: Ui) -> Memo<Mode> {
    ui.state::<Showing>().mode
}

/// Expand or Collapse Tool Calls: the mode chosen until the setting changes, and every line of the thread as it says
/// (what the person opened or closed is forgotten).
pub(crate) fn choose(ui: Ui, m: Mode) {
    let s = ui.state::<Showing>();
    s.chosen.set(Some((m, s.setting.get_untracked())));
    ui.items.with_untracked(|l| {
        for i in l {
            if let Kind::Assistant(a) = &i.kind
                && a.open.with_untracked(Option::is_some)
            {
                a.open.set(None);
            }
        }
    });
}

/// A step's calls: its line (none when its calls join the line of the step before it), each call that waits by
/// itself, its sub-agents' lines.
pub(super) fn list(ui: Ui, send: Send, answer: Answer) -> impl IntoView {
    let (running, mode) = (ui.running, mode(ui));
    let tools = answer.tools;
    let groups = create_memo(move |_| {
        let joins = answer.follows.get();
        tools.with(|ts| calls::groups(ts, running.get(), joins))
    });
    // A waiting call's card has no clock: it does not run.
    let still = create_rw_signal_here(0u64);
    // Hidden, a sub-agent's line is not drawn either (the Tasks view lists them), unless the step was shown in chat.
    let tasks_hidden = create_memo(move |_| mode.get() == Mode::Hidden && answer.open.get() != Some(true));
    dyn_stack(
        move || groups.get(),
        |g: &Group| match g {
            Group::Line => (usize::MAX, 3u8),
            Group::One(n) => (*n, 0),
            Group::Crew { start, .. } => (*start, 2),
        },
        move |g| match g {
            Group::Line => line(ui, send.clone(), answer).into_any(),
            // A sub-agent's call is a line of its own, that opens it in the Tasks view.
            Group::One(n) if tools.with_untracked(|ts| ts.get(n).is_some_and(|t| t.name == "task")) => {
                container(crate::tasks_panel::line(ui, send.clone(), tools, n))
                    .style(move |s| s.width_full().min_width(0.0).apply_if(tasks_hidden.get(), |s| s.hide()))
                    .into_any()
            }
            Group::One(n) => card(ui, send.clone(), tools, n, still, answer.cards).into_any(),
            Group::Crew { start, .. } => {
                let len = create_memo(move |_| {
                    groups.with(|gs| {
                        gs.iter()
                            .find_map(|g| match g {
                                Group::Crew { start: s, len } if *s == start => Some(*len),
                                _ => None,
                            })
                            .unwrap_or(0)
                    })
                });
                container(crate::tasks_panel::crew(ui, send.clone(), tools, start, len))
                    .style(move |s| s.width_full().min_width(0.0).apply_if(tasks_hidden.get(), |s| s.hide()))
                    .into_any()
            }
        },
    )
    .style(|s| s.flex_col().gap(6.0).width_full().min_width(0.0))
}

/// Whether a step's calls draw anything: none when it made none, or all of them are in the line of the step it
/// joins, or (hidden) its line shows nothing, failed nothing and nothing waits.
pub(super) fn draws(ui: Ui, answer: Answer) -> bool {
    let (running, mode) = (ui.running.get(), mode(ui).get());
    let joins = answer.follows.get();
    answer.tools.with(|ts| {
        if ts.is_empty() {
            return false;
        }
        let groups = calls::groups(ts, running, joins);
        if groups.iter().any(|g| *g != Group::Line) {
            return true;
        }
        match (groups.first(), calls::shows(mode, answer.open.get())) {
            (None, _) => false,
            (_, (true, _)) => true,
            // Hidden: only what is pinned, of its own calls or those that join it.
            _ => {
                let pins =
                    |ts: &[Tool]| ts.iter().any(|t| matches!(calls::state(t, running), State::Failed | State::Denied));
                pins(ts) || answer.joined.with(|j| j.iter().any(|a| a.tools.with(|ts| pins(ts))))
            }
        }
    })
}

/// Whether an item of the thread is drawn at all: every one but a step whose calls are all in the line of the step
/// before it and that says nothing itself (its views would be an empty row and a gap). The agent's question (an
/// approval) and a step with a call that waits are always drawn, in every mode.
pub(super) fn drawn(item: &Item, running: bool) -> bool {
    let Kind::Assistant(a) = &item.kind else { return true };
    // Read first: a step that joins none (any step being written) reads nothing more, so its words streamed are not
    // followed here.
    if !a.follows.get() {
        return true;
    }
    let says = a.text.with(|t| !t.trim().is_empty())
        || a.reasoning.with(|r| !r.is_empty())
        || a.notices.with(|n| !n.is_empty())
        || a.usage.with(Option::is_some);
    says || a.tools.with(|ts| ts.iter().any(|t| !calls::in_line(t, running)))
}

/// Whether a step says anything of its own (words, thinking, a notice): one that says nothing may join the line of the
/// step before it.
fn says(a: &Answer) -> bool {
    a.text.with_untracked(|t| !t.trim().is_empty())
        || a.reasoning.with_untracked(|r| !r.is_empty())
        || a.notices.with_untracked(|n| !n.is_empty())
}

/// The lines of the whole thread worked out again (`calls::leads`), after it was made again or had earlier turns put
/// before it: each step that joins the line before it is marked so, and each line's leader told the steps that join
/// it. Set only where it changes.
pub(super) fn join_all(items: &[Item]) {
    let shapes: Vec<calls::Shape> = items
        .iter()
        .map(|i| match &i.kind {
            Kind::Assistant(a) => {
                calls::Shape { step: true, says: says(a), calls: a.tools.with_untracked(|t| !t.is_empty()) }
            }
            _ => calls::Shape::default(),
        })
        .collect();
    let leads = calls::leads(&shapes);
    let mut joined: Vec<Vec<Answer>> = vec![Vec::new(); items.len()];
    for (n, lead) in leads.iter().enumerate() {
        if let (Some(l), Kind::Assistant(a)) = (lead, &items[n].kind) {
            joined[*l].push(*a);
        }
    }
    for (n, i) in items.iter().enumerate() {
        if let Kind::Assistant(a) = &i.kind {
            if a.follows.get_untracked() != leads[n].is_some() {
                a.follows.set(leads[n].is_some());
            }
            if a.joined.with_untracked(|j| *j != joined[n]) {
                a.joined.set(std::mem::take(&mut joined[n]));
            }
        }
    }
}

/// A step's first call came: when the step says nothing and the step right before it made calls, its calls join that
/// step's line (or the line that one joins).
fn join(ui: Ui, answer: Answer) {
    if says(&answer) {
        return;
    }
    let lead = ui.items.with_untracked(|l| {
        let at = l.iter().rposition(|i| matches!(&i.kind, Kind::Assistant(a) if *a == answer))?;
        let before = at.checked_sub(1)?;
        let mut lead = match &l[before].kind {
            Kind::Assistant(b) if b.tools.with_untracked(|t| !t.is_empty()) => before,
            _ => return None,
        };
        while let Kind::Assistant(b) = &l[lead].kind
            && b.follows.get_untracked()
            && lead > 0
        {
            lead -= 1;
        }
        match &l[lead].kind {
            Kind::Assistant(b) => Some(*b),
            _ => None,
        }
    });
    if let Some(lead) = lead {
        answer.follows.set(true);
        lead.joined.update(|j| j.push(answer));
    }
}

/// A count that moves while one of the line's calls runs, and stands still otherwise. Its signals are the view's,
/// gone with it (a step is built again each time it is let go and drawn again): a timer still pending then finds them
/// gone and stops.
fn clock(ui: Ui, busy: Memo<bool>) -> RwSignal<u64> {
    let tick = create_rw_signal_here(0u64);
    let generation = create_rw_signal_here(0u64);
    fn go(ui: Ui, tick: RwSignal<u64>, generation: RwSignal<u64>, g: u64, busy: Memo<bool>) {
        crate::anim::after(ui, 1, move || {
            if generation.try_get_untracked() == Some(g)
                && busy.try_get_untracked() == Some(true)
                && tick.try_update(|n| *n += 1).is_some()
            {
                go(ui, tick, generation, g, busy);
            }
        });
    }
    create_effect(move |was: Option<bool>| {
        let now = busy.get();
        if now && was != Some(true) {
            generation.update(|g| *g += 1);
            go(ui, tick, generation, generation.get_untracked(), busy);
        }
        now
    });
    tick
}

/// A step's line of calls (and those of the steps that join it): its words, the call running live, its chips and the
/// terminal icon; under it, while closed, the calls pinned, and while open every call's card.
fn line(ui: Ui, send: Send, answer: Answer) -> impl IntoView {
    let (t, running, mode) = (ui.colors, ui.running, mode(ui));
    let parts = create_memo(move |_| {
        let mut all = vec![answer];
        answer.joined.with(|j| all.extend_from_slice(j));
        all
    });
    // The line's calls: the step each is of (its place in `parts`), its place there, and the call.
    let calls = create_memo(move |_| {
        let r = running.get();
        let mut out: Vec<(usize, usize, Tool)> = Vec::new();
        parts.with(|ps| {
            for (p, a) in ps.iter().enumerate() {
                a.tools.with(|ts| {
                    out.extend(
                        ts.iter().enumerate().filter(|(_, c)| calls::in_line(c, r)).map(|(n, c)| (p, n, c.clone())),
                    )
                });
            }
        });
        out
    });
    let busy =
        create_memo(move |_| running.get() && calls.with(|cs| cs.iter().any(|c| c.2.began.is_some() && !c.2.done)));
    let tick = clock(ui, busy);

    let words = create_memo(move |_| {
        if busy.get() {
            tick.with(|_| ());
        }
        let r = running.get();
        calls.with(|cs| {
            let secs = cs.iter().find_map(|c| c.2.began.filter(|_| !c.2.done)).map_or(0, |b| b.elapsed().as_secs());
            calls::summary(&refs(cs), r, secs)
        })
    });
    let shown = create_memo(move |_| calls::shows(mode.get(), answer.open.get()));
    // A line of one call that failed says so itself ("Ran make · exit 2"): its card is pinned only while the line is
    // not drawn (hidden).
    let pins = create_memo(move |_| {
        let (r, drawn) = (running.get(), shown.get().0);
        calls.with(|cs| {
            if drawn && cs.len() == 1 {
                return Vec::new();
            }
            calls::pinned(&refs(cs), r).into_iter().map(|k| (cs[k].0, cs[k].1)).collect::<Vec<_>>()
        })
    });
    let chips = create_memo(move |_| calls.with(|cs| calls::chips(&refs(cs))));
    // The icon: the tool's for one call, else a line's; and the first command, for the terminal icon.
    let one = create_memo(move |_| {
        calls.with(|cs| if let [c] = cs.as_slice() { calls::icon_of(&c.2.name) } else { "tools" })
    });
    let command = create_memo(move |_| {
        calls.with(|cs| cs.iter().find(|c| matches!(c.2.name.as_str(), "run_shell" | "run_steps")).map(|c| (c.0, c.1)))
    });
    // Failed: a line's calls that did not run well are counted after its words (one call's, where it stands).
    let failed = create_memo(move |_| {
        let r = running.get();
        calls.with(|cs| match cs.as_slice() {
            [one] => matches!(calls::state(&one.2, r), State::Failed | State::Denied),
            _ => words.with(|w| !w.tail.is_empty()),
        })
    });
    let toggle = move || {
        let (_, open) = shown.get_untracked();
        answer.open.set(Some(!open));
    };
    let live = dyn_container(
        move || words.with(|w| w.live.is_some()),
        move |on| {
            if !on {
                return empty().into_any();
            }
            h_stack((
                crate::widgets::spin::spinner(
                    14.0,
                    move || (!crate::accessibility::still(ui)).then(|| tick.get()),
                    move || t.get().icon,
                ),
                label(move || words.with(|w| w.live.clone().unwrap_or_default()))
                    .style(|s| s.text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)),
            ))
            .style(|s| s.gap(4.0).items_center().min_width(0.0).flex_shrink(1.0_f32))
            .into_any()
        },
    )
    .style(|s| s.min_width(0.0).flex_shrink(1.0_f32));
    let chip_send = send.clone();
    let chip_row = dyn_stack(
        move || chips.get(),
        |c: &super::diffs::Total| (c.path.clone(), c.added, c.removed),
        move |c| edit_chip(ui, chip_send.clone(), c),
    )
    .style(|s| s.gap(4.0).flex_shrink(0.0_f32));
    let to_commands = crate::widgets::tip::tooltip(
        crate::widgets::action(t, "terminal", move || {
            if let Some((p, n)) = command.get_untracked()
                && let Some(a) = parts.with_untracked(|ps| ps.get(p).copied())
            {
                super::activity::show(ui, a, n);
            }
        }),
        || label(|| "Show in Commands"),
    )
    .style(move |s| s.apply_if(command.with(Option::is_none), |s| s.hide()));
    let head = h_stack((
        dyn_container(move || shown.get().1, |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        dyn_container(move || one.get(), |name| icon(name, 14.0)),
        label(move || words.with(|w| w.text.clone())).style(move |s| {
            s.text_ellipsis()
                .min_width(0.0)
                .flex_shrink(1.0_f32)
                .apply_if(words.with(|w| w.text.is_empty()), |s| s.hide())
        }),
        // Where it stands, drawn whole (its words are cut first): words and, when it failed, an icon, never a colour
        // alone.
        h_stack((
            icon("error", 14.0).style(move |s| s.color(t.get().error).apply_if(!failed.get(), |s| s.hide())),
            label(move || words.with(|w| if failed.get() { w.tail.clone() } else { format!("\u{b7} {}", w.tail) })),
        ))
        .style(move |s| {
            s.gap(4.0).items_center().flex_shrink(0.0_f32).apply_if(words.with(|w| w.tail.is_empty()), |s| s.hide())
        }),
        live,
        chip_row,
        empty().style(|s| s.flex_grow(1.0_f32)),
        to_commands,
    ))
    // Reached by the keys: Enter and Space are its click (Floem gives a focused view's click those keys).
    .keyboard_navigable()
    .class(crate::accessibility::FocusRow)
    .on_click_stop(move |_| toggle())
    .style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .min_height(22.0)
            .padding_horiz(4.0)
            .border_radius(4.0)
            .width_full()
            .min_width(0.0)
            .color(c.desc)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .hover(|s| s.background(c.list_hover))
            .apply_if(!shown.get().0, |s| s.hide())
    });
    // While open, every call's card; else those pinned. Built only for what is shown.
    let body = dyn_stack(
        move || {
            let (drawn, open) = shown.get();
            if drawn && open { calls.with(|cs| cs.iter().map(|c| (c.0, c.1)).collect()) } else { pins.get() }
        },
        |k: &(usize, usize)| *k,
        move |(p, n)| {
            let a = parts.with_untracked(|ps| ps.get(p).copied()).unwrap_or(answer);
            card(ui, send.clone(), a.tools, n, tick, a.cards)
        },
    )
    .style(move |s| {
        s.flex_col().gap(6.0).padding_left(if shown.get().0 { 20.0 } else { 0.0 }).width_full().min_width(0.0)
    });
    v_stack((head, body)).style(|s| s.gap(6.0).width_full().min_width(0.0))
}

/// A line's calls, without the step each is of.
fn refs(cs: &[(usize, usize, Tool)]) -> Vec<&Tool> {
    cs.iter().map(|c| &c.2).collect()
}

/// A chip of a file a line's edits changed: its name and "+N −M"; it opens the agent's compare of it.
fn edit_chip(ui: Ui, send: Send, f: super::diffs::Total) -> impl IntoView {
    let t = ui.colors;
    let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
    let (plus, minus) = super::diffs::counts(f.added, f.removed);
    let tip = format!("Compare {} ({})", calls::chip_words(&f), f.path);
    crate::widgets::tip::tooltip(
        h_stack((
            icon(if f.created { "new-file" } else { "file" }, 12.0),
            label(move || name.clone()),
            label(move || plus.clone()).style(move |s| s.color(t.get().added_fg)),
            label(move || minus.clone()).style(move |s| s.color(t.get().removed_fg)),
        ))
        .keyboard_navigable()
        .class(crate::accessibility::FocusRow)
        .on_click_stop({
            let path = f.path.clone();
            move |_| super::diffs::open_compare(ui, &send, &path, f.first)
        })
        .style(move |s| {
            let c = t.get();
            s.gap(4.0)
                .items_center()
                .font_size(12.0)
                .padding_horiz(5.0)
                .border(1.0)
                .border_color(c.widget_border)
                .border_radius(4.0)
                .color(c.link)
                .cursor(CursorStyle::Pointer)
                .hover(|s| s.background(c.list_hover))
        }),
        move || {
            let tip = tip.clone();
            label(move || tip.clone())
        },
    )
}

/// A signal of the view being built (gone with it).
fn create_rw_signal_here<T: 'static>(v: T) -> RwSignal<T> {
    floem::reactive::create_rw_signal(v)
}

/// One call's card: its head, its bar while it runs, what it was asked with and gave when opened (its place in
/// `opened`, its step's), and its file's chip under it.
fn card(
    ui: Ui,
    send: Send,
    tools: RwSignal<Vec<Tool>>,
    n: usize,
    tick: RwSignal<u64>,
    opened: RwSignal<BTreeSet<usize>>,
) -> impl IntoView {
    let t = ui.colors;
    let running = ui.running;
    let me = create_memo(move |_| tools.with(|ts| ts.get(n).cloned().unwrap_or_default()));
    let st = create_memo(move |_| me.with(|m| calls::state(m, running.get())));
    let open = create_memo(move |_| opened.with(|o| o.contains(&n)));
    let shown = create_memo(move |_| open.get() || (st.get() == State::Waiting && me.with(calls::opens_while_waiting)));
    let elapsed = move || me.with(|m| m.began.map(|b| b.elapsed()).unwrap_or_default());
    let status = create_memo(move |_| {
        let s = st.get();
        if s == State::Running {
            tick.with(|_| ());
        }
        me.with(|m| calls::status(m, s, elapsed().as_secs()))
    });
    let title = create_memo(move |_| me.with(|m| (m.name.clone(), calls::main_argument(m))));
    let command = create_memo(move |_| me.with(|m| matches!(m.name.as_str(), "run_shell" | "run_steps")));
    let toggle = move || {
        opened.update(|o| {
            if !o.remove(&n) {
                o.insert(n);
            }
        })
    };
    let to_commands = crate::widgets::tip::tooltip(
        crate::widgets::action(t, "terminal", move || {
            let step = ui.items.with_untracked(|l| {
                l.iter().find_map(|i| match &i.kind {
                    Kind::Assistant(a) if a.tools == tools => Some(*a),
                    _ => None,
                })
            });
            if let Some(a) = step {
                super::activity::show(ui, a, n);
            }
        }),
        || label(|| "Show in Commands"),
    )
    .style(move |s| s.apply_if(!command.get(), |s| s.hide()));
    let head = h_stack((
        dyn_container(move || shown.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        dyn_container(move || me.with(|m| calls::icon_of(&m.name)), |name| icon(name, 14.0)),
        label(move || title.get().0).style(move |s| s.color(t.get().fg).flex_shrink(0.0_f32)),
        label(move || title.get().1).style(|s| {
            s.font_family(MONO_FONT.clone()).font_size(12.0).text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)
        }),
        empty().style(|s| s.flex_grow(1.0_f32)),
        label(move || status.get()).style(|s| s.flex_shrink(0.0_f32).font_size(12.0)),
        state_icon(ui, st, tick),
        to_commands,
    ))
    .keyboard_navigable()
    .class(crate::accessibility::FocusRow)
    .on_click_stop(move |_| toggle())
    .style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .padding_horiz(8.0)
            .padding_vert(4.0)
            .width_full()
            .min_width(0.0)
            .color(c.desc)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .hover(|s| s.background(c.list_hover))
    });
    // The body is made again when it is opened or closed and when the call ends: not as the others' calls change.
    let body_key = create_memo(move |_| (shown.get(), me.with(|m| (m.done, m.status.clone(), m.text.len()))));
    let body_send = send.clone();
    let body = dyn_container(
        move || body_key.get(),
        move |(open, _)| {
            if open { body(ui, body_send.clone(), me.get_untracked()) } else { empty().into_any() }
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    // An edit with its diff has the diff's path in place of the chip; an answer's one edit, the diff alone.
    let chip_of = create_memo(move |_| me.with(|m| if m.ok && m.diff.is_some() { None } else { Chip::of(m) }));
    let lone = create_memo(move |_| tools.with(|ts| super::diffs::lone(ts)));
    let diff_send = send.clone();
    let media_send = send.clone();
    v_stack((
        v_stack((head, bar(ui, me, st, tick), body)).style(move |s| {
            let c = t.get();
            s.width_full()
                .min_width(0.0)
                .border(1.0)
                .border_color(c.widget_border)
                .border_radius(4.0)
                .apply_if(lone.get(), |s| s.hide())
        }),
        dyn_container(
            move || chip_of.get(),
            move |c| match c {
                Some(c) => chip(ui, send.clone(), c).into_any(),
                None => empty().into_any(),
            },
        ),
        super::diffs::under(ui, diff_send, me),
        super::media::under(ui, media_send, me),
    ))
    .style(|s| s.gap(4.0).width_full().min_width(0.0))
}

/// The icon at a card's end: a spinner while it runs, a check, a cross, a "no".
fn state_icon(ui: Ui, st: Memo<State>, tick: RwSignal<u64>) -> impl IntoView {
    let t = ui.colors;
    dyn_container(
        move || st.get(),
        move |s| {
            if s == State::Running {
                return crate::widgets::spin::spinner(
                    14.0,
                    move || (!crate::accessibility::still(ui)).then(|| tick.get()),
                    move || t.get().icon,
                )
                .into_any();
            }
            let name = match s {
                State::Waiting => "question",
                State::Running => "loading",
                State::Done => "check",
                State::Failed => "error",
                State::Denied | State::Interrupted => "circle-slash",
            };
            icon(name, 14.0)
                .style(move |st| {
                    let c = t.get();
                    match s {
                        State::Done => st.color(c.ok),
                        State::Failed => st.color(c.error),
                        _ => st,
                    }
                })
                .into_any()
        },
    )
}

/// The bar under a running call's head: how far it has got when it says, else one that moves once it has run a
/// while.
fn bar(ui: Ui, me: Memo<Tool>, st: Memo<State>, tick: RwSignal<u64>) -> impl IntoView {
    let t = ui.colors;
    let part = move || -> Option<(f64, f64)> {
        if st.get() != State::Running {
            return None;
        }
        me.with(|m| match &m.progress {
            Some(Progress { done, total, .. }) if *total > 0 => {
                Some((0.0, (*done as f64 / *total as f64).min(1.0) * 100.0))
            }
            _ if m.began.is_some_and(|b| b.elapsed() >= BAR_AFTER) => {
                tick.with(|_| ());
                // A third of the width, going across and back in from the left.
                let at = (tick.get_untracked() % 20) as f64 / 20.0;
                Some((at * 130.0 - 30.0, 30.0))
            }
            _ => {
                tick.with(|_| ());
                None
            }
        })
    };
    let part = create_memo(move |_| part());
    empty().style(move |s| {
        let c = t.get();
        match part.get() {
            Some((left, width)) => s
                .height(2.0)
                .width_pct(width.min(100.0 - left.max(0.0)) + left.min(0.0))
                .margin_left(floem::unit::PxPct::Pct(left.max(0.0)))
                .background(c.progress),
            None => s.hide(),
        }
    })
}

/// The chip under a read or an edit: its file and lines, which open them.
fn chip(ui: Ui, send: Send, c: Chip) -> impl IntoView {
    let t = ui.colors;
    let words = c.text();
    h_stack((icon("file", 14.0), label(move || words.clone()).style(|s| s.font_size(12.0).text_ellipsis())))
        .on_click_stop(move |_| {
            if c.first > 0 {
                ui.open_at(&c.path, c.first, &send);
            } else {
                ui.open(&c.path, &send);
            }
        })
        .style(move |s| {
            let c = t.get();
            s.gap(4.0)
                .items_center()
                .padding_horiz(6.0)
                .padding_vert(1.0)
                .margin_left(8.0)
                .border(1.0)
                .border_color(c.widget_border)
                .border_radius(4.0)
                .color(c.link)
                .cursor(CursorStyle::Pointer)
                .max_width_full()
                .hover(|s| s.background(c.list_hover))
        })
}

/// A card opened: what it was asked with, and what it gave. A waiting call's question is the question card's, under
/// it.
fn body(ui: Ui, send: Send, tool: Tool) -> AnyView {
    let t = ui.colors;
    let heading =
        move |words: &'static str| label(move || words).style(move |s| caps(s).font_size(11.0).color(t.get().desc));
    let mut parts: Vec<AnyView> = Vec::new();
    let asked = calls::asked(&tool.arguments);
    if asked != calls::Asked::default() {
        parts.push(heading("Asked with").into_any());
        for (k, v) in asked.short {
            parts.push(
                h_stack((
                    label(move || k.clone()).style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
                    label(move || v.clone()).style(|s| {
                        s.font_family(MONO_FONT.clone())
                            .font_size(12.0)
                            .text_overflow(TextOverflow::Wrap)
                            .min_width(0.0)
                    }),
                ))
                .style(|s| s.gap(8.0).min_width(0.0))
                .into_any(),
            );
        }
        for (k, v) in asked.code {
            let lang = calls::lang_of(&tool, &k);
            parts.push(label(move || k.clone()).style(move |s| s.color(t.get().desc)).into_any());
            parts.push(crate::prose::code(ui, &lang, "", move || v.clone()).into_any());
        }
        if let Some(json) = asked.rest {
            parts.push(crate::prose::code(ui, "json", "", move || json.clone()).into_any());
        }
    }
    if tool.done && !tool.text.is_empty() {
        parts.push(heading("Result").into_any());
        parts.push(result(ui, send, &tool));
        if tool.cut {
            parts.push(label(|| "…").style(move |s| s.color(t.get().desc)).into_any());
        }
    }
    v_stack_from_iter(parts)
        .style(move |s| {
            let c = t.get();
            s.gap(6.0).padding(8.0).width_full().min_width(0.0).border_top(1.0).border_color(c.widget_border)
        })
        .into_any()
}

/// A call's result, by what it holds.
fn result(ui: Ui, send: Send, tool: &Tool) -> AnyView {
    let t = ui.colors;
    let mono = move |text: String, console: bool| {
        label(move || text.clone()).style(move |s| {
            let c = t.get();
            s.font_family(MONO_FONT.clone())
                .font_size(12.0)
                .line_height(1.4)
                .padding(8.0)
                .border_radius(4.0)
                .width_full()
                .min_width(0.0)
                .background(c.code)
                .color(if console { c.fg } else { c.desc })
                .text_overflow(TextOverflow::Wrap)
        })
    };
    match calls::shown(tool) {
        Shown::File { text, lang, .. } => crate::prose::code(ui, &lang, "", move || text.clone()).into_any(),
        Shown::Console(text) => mono(text, true).into_any(),
        Shown::Raw(text) => mono(text, false).into_any(),
        Shown::Locations(all) => v_stack_from_iter(all.into_iter().take(MOST_ROWS).map(|l| {
            let send = send.clone();
            let place = if l.line > 0 { format!("{}:{}", l.path, l.line) } else { l.path.clone() };
            let text = l.text.clone();
            h_stack((
                label(move || place.clone()).style(move |s| s.color(t.get().link).flex_shrink(0.0_f32)),
                label(move || text.clone())
                    .style(|s| s.font_family(MONO_FONT.clone()).font_size(12.0).text_ellipsis().min_width(0.0)),
            ))
            .on_click_stop(move |_| {
                if l.line > 0 {
                    ui.open_at(&l.path, l.line, &send);
                } else {
                    ui.open(&l.path, &send);
                }
            })
            .style(move |s| {
                s.gap(8.0).min_width(0.0).cursor(CursorStyle::Pointer).hover(|s| s.background(t.get().list_hover))
            })
        }))
        .style(|s| s.width_full().min_width(0.0))
        .into_any(),
        Shown::Table(table) => rows(ui, table).into_any(),
    }
}

/// A result's records as a table whose columns sort it: once up, again down.
fn rows(ui: Ui, table: calls::Table) -> impl IntoView {
    let t = ui.colors;
    let sort = create_rw_signal_here(None::<(usize, bool)>);
    let columns = table.columns.clone();
    let all = table.rows;
    let cell = move |text: String, head: bool| {
        label(move || text.clone()).style(move |s| {
            let s = s.width(140.0).padding_horiz(6.0).padding_vert(2.0).text_ellipsis();
            if head { bold(s) } else { s.font_family(MONO_FONT.clone()).font_size(12.0) }
        })
    };
    let head = floem::views::h_stack_from_iter(columns.iter().enumerate().map(|(i, name)| {
        let name = name.clone();
        let mark = move || match sort.get() {
            Some((c, down)) if c == i => {
                if down {
                    " ↓"
                } else {
                    " ↑"
                }
            }
            _ => "",
        };
        label(move || format!("{name}{}", mark()))
            .on_click_stop(move |_| {
                sort.update(|s| {
                    *s = Some(match *s {
                        Some((c, false)) if c == i => (i, true),
                        _ => (i, false),
                    })
                })
            })
            .style(move |s| {
                bold(s).width(140.0).padding_horiz(6.0).padding_vert(2.0).text_ellipsis().cursor(CursorStyle::Pointer)
            })
    }))
    .style(move |s| s.border_bottom(1.0).border_color(t.get().widget_border));
    let body = dyn_container(
        move || sort.get(),
        move |by| {
            let list = match by {
                Some((c, down)) => calls::sorted(&all, c, down),
                None => all.clone(),
            };
            v_stack_from_iter(
                list.into_iter()
                    .take(MOST_ROWS)
                    .map(|r| floem::views::h_stack_from_iter(r.into_iter().map(|v| cell(v, false)))),
            )
            .into_any()
        },
    );
    floem::views::scroll(v_stack((head, body))).style(|s| s.width_full().min_width(0.0))
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{self, command};
    commands::add(command(EXPAND, "Chat", "Expand Tool Calls", |ui, _| choose(ui, Mode::Expanded)));
    commands::add(command(COLLAPSE, "Chat", "Collapse Tool Calls", |ui, _| choose(ui, Mode::Collapsed)));
    // Hidden, the line under a turn whose calls are not drawn: how many it made, and Show (the Commands list).
    super::slots::add_item(super::slots::ItemSlot::AnswerFoot, "hidden-calls", 5, |ui, send, item| {
        let id = item.id;
        let mode = mode(ui);
        super::slots::when(
            move || mode.get() == Mode::Hidden && ui.items.with(|l| last_line_of_turn(l, id)),
            move || hidden_line(ui, send.clone(), id).into_any(),
        )
    });
}

/// Whether the step `id` is the last of its turn that is drawn as a step of its own: no step after it before the next
/// request but those whose calls join a line (they draw nothing of their own).
fn last_line_of_turn(items: &[Item], id: u64) -> bool {
    let Some(at) = items.iter().position(|i| i.id == id) else { return false };
    let lead = |i: &Item| matches!(&i.kind, Kind::Assistant(a) if !a.follows.get());
    lead(&items[at]) && !items[at + 1..crate::model::turn_of(items, at).end].iter().any(lead)
}

/// Under the last step of a turn whose calls are hidden: "12 tool calls · Show", the call that runs said live, and
/// Show opens the Commands list. Hidden while the turn made none.
fn hidden_line(ui: Ui, send: Send, id: u64) -> impl IntoView {
    let (t, running) = (ui.colors, ui.running);
    let words = create_memo(move |_| {
        let r = running.get();
        ui.items.with(|l| {
            let Some(at) = l.iter().position(|i| i.id == id) else { return (0, None) };
            let (mut n, mut live) = (0, None);
            for i in &l[crate::model::turn_of(l, at)] {
                if let Kind::Assistant(a) = &i.kind {
                    a.tools.with(|ts| {
                        n += ts.len();
                        if live.is_none() {
                            live = ts.iter().find(|c| calls::state(c, r) == State::Running).map(|c| calls::live(c, 0));
                        }
                    });
                }
            }
            (n, live)
        })
    });
    let show = label(|| "Show")
        .keyboard_navigable()
        .class(crate::accessibility::FocusRow)
        .on_click_stop(move |_| {
            crate::commands::run(ui, &send, super::activity::SHOW);
        })
        .style(move |s| {
            let c = t.get();
            s.color(c.link).cursor(CursorStyle::Pointer).hover(|s| s.color(c.link_active))
        });
    h_stack((
        icon("tools", 14.0),
        label(move || {
            let (n, live) = words.get();
            match live {
                Some(l) => format!("{} \u{b7} {l}", calls::hidden_line(n)),
                None => calls::hidden_line(n),
            }
        }),
        label(|| "\u{b7}"),
        show,
    ))
    .style(move |s| {
        s.gap(6.0)
            .items_center()
            .margin_top(6.0)
            .font_size(12.0)
            .color(t.get().desc)
            .apply_if(words.with(|w| w.0 == 0), |s| s.hide())
    })
}

/// The call of an id, changed where it is: in the answer being written, or in one before the agent's question
/// that it waited on; false when there is none of it.
fn change(ui: Ui, id: &str, f: impl FnOnce(&mut Tool)) -> bool {
    if id.is_empty() {
        return false;
    }
    let held = ui.items.with_untracked(|l| {
        l.iter().rev().find_map(|i| match &i.kind {
            Kind::Assistant(a) if a.tools.with_untracked(|ts| ts.iter().any(|t| t.id == id && !t.done)) => {
                Some(a.tools)
            }
            _ => None,
        })
    });
    let Some(tools) = held else { return false };
    tools.update(|ts| {
        if let Some(t) = ts.iter_mut().rev().find(|t| t.id == id && !t.done) {
            f(t);
        }
    });
    true
}

/// A call that is new to the step its calls come to, put in it (under the step's words; the words after its calls
/// are the next step's).
fn add(ui: Ui, answer: &Answer, tool: Tool) {
    let first = answer.tools.with_untracked(Vec::is_empty);
    answer.tools.update(|t| t.push(tool));
    if first {
        join(ui, *answer);
    }
}

/// The session's messages that are a call's (waiting, begun, going, ended), taken in. Never taken away from the
/// rest of the window (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let id = m["id"].as_str().unwrap_or("");
    match m["type"].as_str().unwrap_or("") {
        "tool_waiting" => {
            if !change(ui, id, |t| t.status = "waiting".into())
                && let Kind::Assistant(answer) = ui.current().kind
            {
                let waiting =
                    Tool { status: "waiting".into(), ok: true, text: String::new(), ..Tool::from_json(m, false) };
                add(ui, &answer, waiting);
            }
        }
        "tool_start" => {
            let said = Tool::from_json(m, false);
            let began = Some(Instant::now());
            let found = change(ui, id, |t| {
                t.status = "running".into();
                t.began = began;
                if !said.arguments.is_null() {
                    t.arguments = said.arguments.clone();
                }
                if !said.subject.is_empty() {
                    t.subject = said.subject.clone();
                }
            });
            if !found && let Kind::Assistant(answer) = ui.current().kind {
                let started = Tool { ok: true, text: String::new(), status: "running".into(), began, ..said };
                add(ui, &answer, started);
            }
        }
        "tool_progress" => {
            let progress = Progress {
                done: m["progress"].as_f64().unwrap_or(0.0).max(0.0) as u64,
                total: m["total"].as_f64().unwrap_or(0.0).max(0.0) as u64,
                message: m["message"].as_str().unwrap_or("").to_string(),
            };
            change(ui, id, |t| t.progress = Some(progress));
        }
        "tool_end" => {
            // The call as it ended: what the session says of it now, over what it said when it began (its
            // arguments kept when the end says none).
            let ended = Tool { ok: m["ok"] == true, ..Tool::from_json(m, true) };
            let end = |t: &mut Tool| {
                let arguments = std::mem::take(&mut t.arguments);
                *t = ended.clone();
                if t.arguments.is_null() {
                    t.arguments = arguments;
                }
            };
            // The call it ends: the one of its id, wherever it is; for a session that does not number its calls,
            // the last one of its name and subject in the answer being written that has not ended.
            if !change(ui, id, end)
                && let Kind::Assistant(answer) = ui.current().kind
            {
                let same = |t: &Tool| id.is_empty() && !t.done && t.name == ended.name && t.subject == ended.subject;
                if answer.tools.with_untracked(|ts| ts.iter().any(same)) {
                    answer.tools.update(|ts| ts.iter_mut().rev().find(|t| same(t)).into_iter().for_each(end));
                } else {
                    add(ui, &answer, ended.clone());
                }
            }
        }
        "turn_end" => ui.items.with_untracked(|l| {
            for i in l {
                if let Kind::Assistant(a) = &i.kind
                    && a.tools.with_untracked(|ts| ts.iter().any(|t| !t.done))
                {
                    a.tools.update(|ts| ts.iter_mut().for_each(settle));
                }
            }
        }),
        _ => {}
    }
    false
}

/// A call not ended when its turn ended, said as one its turn's end interrupted: so the next turn's start does not
/// make it run again.
fn settle(t: &mut Tool) {
    if !t.done {
        t.done = true;
        t.ok = false;
        t.status = "skipped".into();
        t.began = None;
    }
}

/// A kept step's calls, as the session says them: each with what it kept of it (`tool_calls`), else by their
/// names alone (`tools`).
/// One that has not ended in a turn that has (`running` false) was interrupted.
pub(super) fn kept(msg: &Value, running: bool) -> Vec<Tool> {
    match msg["tool_calls"].as_array() {
        Some(all) => all
            .iter()
            .map(|v| {
                let mut t = Tool::from_json(v, v["done"] == true);
                if !running {
                    settle(&mut t);
                }
                t
            })
            .collect(),
        None => msg["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str())
            .map(|n| Tool { name: n.into(), done: true, ok: true, ..Tool::default() })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_call_waits_then_runs_goes_and_ends_in_one_card() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        ui.push(Kind::assistant(ui.scope));
        let said = |v: Value| take(ui, &v, &send);
        said(
            json!({"type": "tool_waiting", "id": "c1", "name": "run_shell", "subject": "ls", "arguments": {"command": "ls"}}),
        );
        said(
            json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "ls", "arguments": {"command": "ls"}}),
        );
        said(json!({"type": "tool_progress", "id": "c1", "progress": 2.0, "total": 5.0, "message": ""}));
        let Kind::Assistant(answer) = ui.current().kind else { panic!("an answer") };
        let now = answer.tools.get_untracked();
        assert_eq!(now.len(), 1);
        assert!(now[0].began.is_some() && now[0].status == "running");
        assert_eq!(now[0].progress.as_ref().map(|p| (p.done, p.total)), Some((2, 5)));
        said(
            json!({"type": "tool_end", "id": "c1", "name": "run_shell", "subject": "ls", "ok": true, "text": "a", "ms": 40, "status": "done"}),
        );
        let now = answer.tools.get_untracked();
        assert_eq!(
            (now.len(), now[0].done, now[0].ms, now[0].arguments["command"].clone()),
            (1, true, 40, json!("ls"))
        );
    }

    #[test]
    fn a_call_asked_about_runs_and_ends_in_its_card_though_the_question_came_after_it() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let said = |v: Value| take(ui, &v, &send);
        said(json!({"type": "tool_waiting", "id": "c1", "name": "edit_file", "subject": "a.rs"}));
        ui.push(Kind::Notice("the question".into()));
        said(json!({"type": "tool_start", "id": "c1", "name": "edit_file", "subject": "a.rs"}));
        said(json!({"type": "tool_end", "id": "c1", "name": "edit_file", "subject": "a.rs", "ok": true, "text": "ok"}));
        let answers: Vec<Vec<Tool>> = ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| if let Kind::Assistant(a) = &i.kind { Some(a.tools.get_untracked()) } else { None })
                .collect()
        });
        assert_eq!(answers.len(), 1, "no answer is begun for the call's start");
        assert!(answers[0][0].done && answers[0][0].ok);
    }

    #[test]
    fn a_kept_step_reads_its_calls_and_an_older_one_their_names() {
        let step = json!({"tools": ["grep"], "tool_calls": [
            {"id": "a", "name": "grep", "arguments": {"pattern": "x"}, "done": true, "ok": true, "text": "a:1: x", "ms": 5},
            {"id": "b", "name": "read_file", "done": false},
        ]});
        let calls = kept(&step, true);
        assert_eq!((calls[0].ms, calls[0].done, calls[1].done), (5, true, false));
        // In a turn that ended, one not ended was interrupted, and stays so when another turn runs.
        let calls = kept(&step, false);
        assert_eq!(calls::state(&calls[1], true), State::Interrupted);
        assert_eq!(calls::state(&calls[0], true), State::Done);
        assert_eq!(kept(&json!({"tools": ["grep"]}), false)[0].name, "grep");
    }

    #[test]
    fn a_call_cut_off_by_its_turns_end_was_interrupted_and_an_id_used_again_is_a_call_of_its_own() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let said = |v: Value| take(ui, &v, &send);
        said(json!({"type": "tool_start", "id": "call_0", "name": "grep", "subject": "x"}));
        said(json!({"type": "tool_end", "id": "call_0", "name": "grep", "subject": "x", "ok": true, "text": "a"}));
        said(json!({"type": "tool_start", "id": "call_0", "name": "run_shell", "subject": "make"}));
        said(json!({"type": "turn_end", "ok": false, "stopped": true}));
        let Kind::Assistant(answer) = ui.current().kind else { panic!("an answer") };
        let now = answer.tools.get_untracked();
        assert_eq!(now.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["grep", "run_shell"]);
        assert_eq!((now[0].text.as_str(), calls::state(&now[0], true)), ("a", State::Done));
        assert_eq!((calls::state(&now[1], true), now[1].began), (State::Interrupted, None));
    }

    #[test]
    fn a_steps_calls_go_under_its_words_and_the_words_after_them_are_the_next_steps() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "I'll look first."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "ls"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "ok": true, "text": "a"}));
        take(json!({"type": "text", "delta": "Done."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c2", "name": "grep", "subject": "x"}));
        // A step that says no words: its calls are a step of their own all the same.
        take(json!({"type": "tool_end", "id": "c2", "name": "grep", "ok": true, "text": "b"}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c3", "name": "read_file", "subject": "a.rs"}));
        let steps: Vec<(String, Vec<String>)> = ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match &i.kind {
                    Kind::Assistant(a) => Some((
                        a.text.get_untracked(),
                        a.tools.with_untracked(|t| t.iter().map(|t| t.id.clone()).collect()),
                    )),
                    _ => None,
                })
                .collect()
        });
        let step = |words: &str, calls: &[&str]| (words.to_string(), calls.iter().map(|c| c.to_string()).collect());
        assert_eq!(steps, [step("I'll look first.", &["c1"]), step("Done.", &["c2"]), step("", &["c3"])]);
    }

    /// The thread's steps, each as its calls' ids, whether it joins the line before it, and the steps that join its.
    fn lines(ui: Ui) -> Vec<(Vec<String>, bool, usize)> {
        ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match &i.kind {
                    Kind::Assistant(a) => Some((
                        a.tools.with_untracked(|t| t.iter().map(|t| t.id.clone()).collect()),
                        a.follows.get_untracked(),
                        a.joined.with_untracked(Vec::len),
                    )),
                    _ => None,
                })
                .collect()
        })
    }

    #[test]
    fn steps_of_calls_only_join_the_line_before_them_as_they_come_and_read_back() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "I'll look first."}));
        take(json!({"type": "step_end"}));
        let call = |id: &str| {
            take(json!({"type": "tool_start", "id": id, "name": "grep", "subject": "x"}));
            take(json!({"type": "tool_end", "id": id, "name": "grep", "ok": true, "text": "a"}));
        };
        call("c1");
        take(json!({"type": "step_end"}));
        call("c2");
        take(json!({"type": "step_end"}));
        call("c3");
        // Words again: a line of their own.
        take(json!({"type": "text", "delta": "Then this."}));
        take(json!({"type": "step_end"}));
        call("c4");
        let ids = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        let live =
            vec![(ids(&["c1"]), false, 2), (ids(&["c2"]), true, 0), (ids(&["c3"]), true, 0), (ids(&["c4"]), false, 0)];
        assert_eq!(lines(ui), live);
        // The steps that join a line are drawn in it, and take no room of their own (no gap): the agent's question
        // between two steps would end the line.
        let follower =
            ui.items.with_untracked(|l| l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).nth(1).cloned());
        assert!(!drawn(&follower.expect("a step"), true));
        // Read back from the session: the same lines.
        let kept = |text: &str, id: &str| json!({"role": "assistant", "text": text, "tool_calls": [{"id": id, "name": "grep", "done": true, "ok": true}]});
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "go", "q": 1},
            kept("I'll look first.", "c1"), kept("", "c2"), kept("", "c3"), kept("Then this.", "c4"),
        ]}));
        assert_eq!(lines(ui), live);
        // A request between two steps begins a turn: a step of calls only after it leads its own line.
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "go", "q": 1}, kept("I'll look first.", "c1"),
            {"role": "user", "text": "more", "q": 2}, kept("", "c2"),
        ]}));
        assert_eq!(lines(ui), [(ids(&["c1"]), false, 0), (ids(&["c2"]), false, 0)]);
    }

    #[test]
    fn a_lines_open_state_is_the_steps_own_through_its_calls_grouped_again_and_a_mode_chosen() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        ui.push(Kind::assistant(ui.scope));
        let said = |v: Value| take(ui, &v, &send);
        said(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "ls"}));
        let Kind::Assistant(answer) = ui.current().kind else { panic!("an answer") };
        // Opened by the person, its first card too.
        answer.open.set(Some(true));
        answer.cards.update(|c| {
            c.insert(0);
        });
        // Its calls change, and are grouped again (one waits by itself, then runs in the line): what was opened is
        // the step's, not a view's, so a view made again for it (re-keyed, let go and drawn again) shows the same.
        said(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "ok": false, "text": "Exit code 1\n"}));
        said(json!({"type": "tool_waiting", "id": "c2", "name": "run_shell", "subject": "rm x"}));
        assert_eq!(calls::groups(&answer.tools.get_untracked(), true, false), [Group::Line, Group::One(1)]);
        said(json!({"type": "tool_start", "id": "c2", "name": "run_shell", "subject": "rm x"}));
        assert_eq!(calls::groups(&answer.tools.get_untracked(), true, false), [Group::Line]);
        assert_eq!((answer.open.get_untracked(), answer.cards.get_untracked().contains(&0)), (Some(true), true));
        assert_eq!(calls::shows(mode(ui).get_untracked(), answer.open.get_untracked()), (true, true));
        // Collapse Tool Calls: the lines as the mode says, what was chosen forgotten; the setting is collapsed still.
        choose(ui, Mode::Expanded);
        assert_eq!((mode(ui).get_untracked(), answer.open.get_untracked()), (Mode::Expanded, None));
        choose(ui, Mode::Collapsed);
        assert_eq!(calls::shows(mode(ui).get_untracked(), answer.open.get_untracked()), (true, false));
    }

    #[test]
    fn an_approval_and_a_call_waiting_for_it_are_drawn_in_every_mode() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Cleaning."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "ls"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "ok": true, "text": "Exit code 0\n"}));
        take(json!({"type": "step_end"}));
        // A step of calls only, its call waiting for the person, who is asked.
        take(json!({"type": "tool_waiting", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "rm -rf build", "question": "Run this?"}));
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            let all = ui.items.get_untracked();
            let ask = all.iter().find(|i| matches!(i.kind, Kind::Ask { .. })).expect("the question");
            assert!(drawn(ask, true), "the question is drawn ({m:?})");
            let Some(Item { kind: Kind::Assistant(waits), .. }) =
                all.iter().rev().find(|i| matches!(i.kind, Kind::Assistant(_))).cloned()
            else {
                panic!("a step")
            };
            let item = all.iter().find(|i| matches!(&i.kind, Kind::Assistant(a) if *a == waits)).expect("its item");
            assert!(drawn(item, true) && draws(ui, waits), "the call that waits is drawn ({m:?})");
            assert_eq!(
                calls::groups(&waits.tools.get_untracked(), true, waits.follows.get_untracked()),
                [Group::One(0)]
            );
        }
        // Hidden, the first step's line draws nothing (nothing failed), and its step draws no calls.
        let first = ui.items.with_untracked(|l| {
            l.iter().find_map(|i| match i.kind {
                Kind::Assistant(a) => Some(a),
                _ => None,
            })
        });
        assert!(!draws(ui, first.expect("a step")));
    }
}
