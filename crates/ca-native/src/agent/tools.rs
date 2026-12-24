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
use super::control;
use crate::icons::icon;
use crate::model::{Answer, Item, Kind, Progress, Tool};
use crate::state::{Send, Ui};
use crate::widgets::look;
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

/// The steps of the thread's turns that have something under them, worked out once in a walk of the thread as it
/// changes, not by each step drawn (each would walk it): `files`, each turn's last step once it is over (as
/// `diffs::last_answer` says: the files its edits changed are under it); `last`, each turn's last step, a note not
/// ending one (as `rating::last_of_turn` says: the one rated); `under`, those with what is under a turn (`files`, and
/// `last` while no turn runs); `feet`, each turn's last step drawn as a step of its own (no step after it but those
/// that join a line), which has the hidden line under it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Ends {
    pub files: std::collections::HashSet<u64>,
    pub last: std::collections::HashSet<u64>,
    pub under: std::collections::HashSet<u64>,
    pub feet: std::collections::HashSet<u64>,
}

impl Ends {
    /// Of the thread's items, while a turn runs (`busy`) or not. Each step's `follows` is followed.
    pub fn of(items: &[Item], busy: bool) -> Ends {
        let mut ends = Ends::default();
        // Walked from the end: whether a step (of each kind) was seen since the turn's end, and whether the turn
        // walked is the last (it runs while `busy`).
        let (mut answer, mut rated, mut lead, mut last_turn) = (false, false, false, true);
        for i in items.iter().rev() {
            if i.begins_turn() {
                (answer, lead, last_turn) = (false, false, false);
            }
            if matches!(&i.kind, Kind::User(q) if q.begins_question()) {
                rated = false;
            }
            let Kind::Assistant(a) = &i.kind else { continue };
            let files = !answer && (!busy || !last_turn);
            if files {
                ends.files.insert(i.id);
            }
            if !rated {
                ends.last.insert(i.id);
            }
            if files || (!busy && !rated) {
                ends.under.insert(i.id);
            }
            if !lead && !a.follows.get() {
                ends.feet.insert(i.id);
                lead = true;
            }
            (answer, rated) = (true, true);
        }
        ends
    }
}

#[derive(Clone, Copy)]
struct Thread {
    ends: Memo<Ends>,
}

impl crate::ext::State for Thread {
    fn new(ui: Ui) -> Thread {
        Thread { ends: ui.scope.create_memo(move |_| ui.items.with(|l| Ends::of(l, ui.running.get()))) }
    }
}

/// The thread's `Ends`, followed.
pub(super) fn ends(ui: Ui) -> Memo<Ends> {
    ui.state::<Thread>().ends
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
    // Hidden, a sub-agent's line or crew is not drawn either (the Tasks view lists them) unless one of its calls failed,
    // was not allowed or waits, or the step was shown in chat (`calls::group_shown`).
    let hidden = move |g: Group| {
        create_memo(move |_| !tools.with(|ts| calls::group_shown(ts, g, running.get(), mode.get(), answer.open.get())))
    };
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
                let hidden = hidden(g);
                container(crate::tasks_panel::line(ui, send.clone(), tools, n))
                    .style(move |s| s.width_full().min_width(0.0).apply_if(hidden.get(), |s| s.hide()))
                    .into_any()
            }
            // A call that waits is said once, by its question's card, when that is in the thread.
            Group::One(n) => {
                let hidden = create_memo(move |_| {
                    let asks = asked(ui, answer);
                    tools.with(|ts| ts.get(n).is_some_and(|t| calls::asked_for(t, running.get(), &asks)))
                });
                container(card(ui, send.clone(), tools, n, still, answer.cards))
                    .style(move |s| s.width_full().min_width(0.0).apply_if(hidden.get(), |s| s.hide()))
                    .into_any()
            }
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
                let hidden = create_memo(move |_| {
                    let g = Group::Crew { start, len: len.get() };
                    !tools.with(|ts| calls::group_shown(ts, g, running.get(), mode.get(), answer.open.get()))
                });
                container(crate::tasks_panel::crew(ui, send.clone(), tools, start, len))
                    .style(move |s| s.width_full().min_width(0.0).apply_if(hidden.get(), |s| s.hide()))
                    .into_any()
            }
        },
    )
    .style(|s| s.flex_col().gap(6.0).width_full().min_width(0.0))
}

/// The questions in the thread after the step `answer` not answered yet, by their tool and subject, while one of its
/// calls waits for the person: such a question stands for the call it asks about (`calls::asked_for`); one answered
/// stands for none, so a later call of the same tool and subject that waits with no question of its own has its card.
/// Tracked; the thread is read only while one of its calls waits, so a step is not followed through every item pushed.
fn asked(ui: Ui, answer: Answer) -> Vec<(String, String)> {
    let running = ui.running.get();
    if !answer.tools.with(|ts| ts.iter().any(|t| calls::may_be_asked_for(t, running))) {
        return Vec::new();
    }
    ui.items.with(|l| {
        let mut asks = Vec::new();
        for i in l.iter().rev() {
            match &i.kind {
                Kind::Ask { asked, answer, .. } if answer.with(Option::is_none) => {
                    asks.push((asked.tool.clone(), asked.subject.clone()))
                }
                Kind::Questions { .. } => asks.push((super::ask_person::TOOL.into(), String::new())),
                Kind::Assistant(a) if a.tools == answer.tools => break,
                _ => {}
            }
        }
        asks
    })
}

/// Whether a step's calls draw anything: none when it made none, or all of them are in the line of the step it
/// joins; or (hidden) its line shows nothing and pins nothing, its sub-agents' lines are not drawn and nothing waits.
pub(super) fn draws(ui: Ui, answer: Answer) -> bool {
    let (running, mode, open) = (ui.running.get(), mode(ui).get(), answer.open.get());
    let joins = answer.follows.get();
    let asks = asked(ui, answer);
    answer.tools.with(|ts| {
        calls::groups(ts, running, joins).into_iter().any(|g| {
            // A line's calls' states, of its own calls and those that join it, read only when it is not drawn
            // itself (hidden): what it pins then.
            let mut line = Vec::new();
            if g == Group::Line && !calls::shows(mode, open).0 {
                let mut of = |ts: &[Tool]| {
                    line.extend(ts.iter().filter(|t| calls::in_line(t, running)).map(|t| calls::state(t, running)))
                };
                of(ts);
                answer.joined.with(|j| j.iter().for_each(|a| a.tools.with(|ts| of(ts))));
            }
            calls::group_draws(ts, g, &line, running, mode, open, &asks)
        })
    })
}

/// Whether an item of the thread is drawn at all: every one but a step of calls only that says nothing itself and
/// draws no call (its views would be an empty row and a gap): one whose calls are all in the line of the step before
/// it, or (hidden) one whose line is not drawn and pins nothing. The agent's question (an approval) and a call that
/// waits are always drawn, in every mode. A step of calls only that is its turn's last, once the turn is over, is
/// drawn too: what is under a turn (the files it changed, its rating) is under it; and (hidden) a turn's last step
/// drawn as a step of its own, which has the line of the turn's calls under it.
pub(super) fn drawn(ui: Ui, item: &Item) -> bool {
    let Kind::Assistant(a) = &item.kind else { return true };
    // Read first: a step that joins none and made no call (a step being written, its words first) reads nothing more,
    // so its words streamed are not followed here.
    let follows = a.follows.get();
    if !follows && a.tools.with(Vec::is_empty) {
        return true;
    }
    let says = a.text.with(|t| !t.trim().is_empty())
        || a.reasoning.with(|r| !r.is_empty())
        || a.notices.with(|n| !n.is_empty())
        || a.usage.with(Option::is_some);
    if says || draws(ui, *a) {
        return true;
    }
    // A foot has only the hidden line under it (`register`'s "hidden-calls"), drawn while the calls are hidden: in the
    // other modes a foot that draws nothing else would be an empty row and a gap (a turn's first step of no words whose
    // only call waits, its question saying it).
    let hidden = mode(ui).get() == Mode::Hidden;
    ends(ui).with(|e| e.under.contains(&item.id) || (!follows && hidden && e.feet.contains(&item.id)))
}

/// Whether a step says anything of its own (words, thinking): one that says nothing may join the line of the step
/// before it. Only what the session keeps of a step counts (a notice over it is not kept), so a turn's lines are the
/// same as it streams and read back.
fn says(a: &Answer) -> bool {
    a.text.with_untracked(|t| !t.trim().is_empty()) || a.reasoning.with_untracked(|r| !r.is_empty())
}

/// Whether an item is one the session does not keep in the thread it gives back (the agent's question, a notice of
/// its own, a request waiting to be sent): a line goes on past it, as it would read back, where it is not there.
fn passed_over(i: &Item) -> bool {
    i.kind.asks() || matches!(i.kind, Kind::Notice(_) | Kind::Queued { .. })
}

/// The step whose line the calls of a step that says nothing at `at` would join: the step before it (past what the
/// session does not keep) when that one has a line of its own (`calls::lines`), or the step it joins.
pub(super) fn lead_before(items: &[Item], at: usize) -> Option<usize> {
    let mut lead = items[..at].iter().rposition(|i| !passed_over(i))?;
    loop {
        let Kind::Assistant(b) = &items[lead].kind else { return None };
        if b.tools.with_untracked(Vec::is_empty) {
            return None;
        }
        if !b.follows.get_untracked() {
            return b.tools.with_untracked(|ts| calls::lines(ts)).then_some(lead);
        }
        lead = items[..lead].iter().rposition(|i| !passed_over(i))?;
    }
}

/// The lines of the whole thread worked out again (`calls::leads`), after it was made again or had earlier turns put
/// before it: each step that joins the line before it is marked so, and each line's leader told the steps that join
/// it. Set only where it changes.
pub(super) fn join_all(items: &[Item]) {
    let shapes: Vec<calls::Shape> = items
        .iter()
        .map(|i| match &i.kind {
            Kind::Assistant(a) => calls::Shape {
                step: true,
                says: says(a),
                calls: a.tools.with_untracked(|t| !t.is_empty()),
                line: a.tools.with_untracked(|t| calls::lines(t)),
                passed: false,
            },
            _ => calls::Shape { passed: passed_over(i), ..calls::Shape::default() },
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

/// A step's first call came: when the step says nothing and the step before it (past the agent's question or a
/// notice: `lead_before`) made calls, its calls join that step's line (or the line that one joins).
fn join(ui: Ui, answer: Answer) {
    if says(&answer) {
        return;
    }
    let lead = ui.items.with_untracked(|l| {
        let at = l.iter().rposition(|i| matches!(&i.kind, Kind::Assistant(a) if *a == answer))?;
        match &l[lead_before(l, at)?].kind {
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
///
/// It keeps where each of its calls is and the little it says of it (`calls::Fact`), not the calls: a call that
/// changes is not copied with all the others, and only the call that runs is read again at the clock's ticks.
fn line(ui: Ui, send: Send, answer: Answer) -> impl IntoView {
    let (t, running, mode) = (ui.colors, ui.running, mode(ui));
    let parts = create_memo(move |_| {
        let mut all = vec![answer];
        answer.joined.with(|j| all.extend_from_slice(j));
        all
    });
    // The line's calls: where each is (its step's place in `parts`, its place there), and what the line says of it.
    let facts = create_memo(move |_| {
        let r = running.get();
        let (mut keys, mut facts): (Vec<(usize, usize)>, Vec<calls::Fact>) = (Vec::new(), Vec::new());
        parts.with(|ps| {
            for (p, a) in ps.iter().enumerate() {
                a.tools.with(|ts| {
                    for (n, c) in ts.iter().enumerate().filter(|(_, c)| calls::in_line(c, r)) {
                        keys.push((p, n));
                        facts.push(calls::Fact::of(c, r));
                    }
                });
            }
        });
        (keys, facts)
    });
    let busy = create_memo(move |_| facts.with(|(_, fs)| fs.iter().any(|f| f.state == State::Running)));
    let tick = clock(ui, busy);
    // What it did and where it stands: worked out again as its calls change, not at the clock's ticks.
    let said = create_memo(move |_| {
        facts.with(|(ks, fs)| match ks.as_slice() {
            [k] => read(parts, *k, |c| calls::said_of(fs, Some(c))).unwrap_or_default(),
            _ => calls::said_of(fs, None),
        })
    });
    // The call that runs, live ("Running cargo test · 12s"): it alone is read at each tick.
    let live = create_memo(move |_| {
        let first = facts.with(|(ks, fs)| fs.iter().position(|f| f.state == State::Running).map(|i| ks[i]))?;
        tick.with(|_| ());
        read(parts, first, |c| {
            let secs = c.began.map_or(0, |b| b.elapsed().as_secs());
            facts.with_untracked(|(_, fs)| calls::live_of(fs, Some(c), secs))
        })
        .flatten()
    });
    let shown = create_memo(move |_| calls::shows(mode.get(), answer.open.get()));
    // A line of one call that failed says so itself ("Ran make · exit 2"): its card is pinned only while the line is
    // not drawn (hidden).
    let pins = create_memo(move |_| {
        let drawn = shown.get().0;
        facts.with(|(ks, fs)| {
            let states: Vec<State> = fs.iter().map(|f| f.state).collect();
            calls::pinned_of(&states, drawn).into_iter().map(|i| ks[i]).collect::<Vec<_>>()
        })
    });
    // The edits that went well, and the files they changed (their diffs come with their ends).
    let edits = create_memo(move |_| {
        facts.with(|(ks, fs)| {
            ks.iter()
                .zip(fs)
                .filter(|(_, f)| {
                    f.state == State::Done && matches!(f.name.as_str(), "edit_file" | "write_file" | "notebook_edit")
                })
                .map(|(k, _)| *k)
                .collect::<Vec<_>>()
        })
    });
    let chips = create_memo(move |_| {
        edits.with(|es| {
            let diffs: Vec<std::rc::Rc<crate::model::EditDiff>> = es
                .iter()
                .filter_map(|k| {
                    let a = parts.with_untracked(|ps| ps.get(k.0).copied())?;
                    a.tools.with_untracked(|ts| ts.get(k.1).and_then(|c| c.diff.clone()))
                })
                .collect();
            super::diffs::totals_of(diffs.iter().map(|d| &**d))
        })
    });
    // The icon: the tool's for one call, else a line's; and the first command, for the terminal icon.
    let one = create_memo(move |_| {
        facts.with(|(_, fs)| if let [f] = fs.as_slice() { calls::icon_of(&f.name) } else { "tools" })
    });
    let command = create_memo(move |_| {
        facts.with(|(ks, fs)| {
            ks.iter().zip(fs).find(|(_, f)| matches!(f.name.as_str(), "run_shell" | "run_steps")).map(|(k, _)| *k)
        })
    });
    // Failed: a call of the line failed or was not allowed (one interrupted is only counted in its words).
    let failed = create_memo(move |_| facts.with(|(_, fs)| fs.iter().any(|f| calls::pins(f.state))));
    let toggle = move || {
        let (_, open) = shown.get_untracked();
        answer.open.set(Some(!open));
    };
    let live_view = dyn_container(
        move || live.with(Option::is_some),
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
                label(move || live.get().unwrap_or_default())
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
    // Cut well before the line's words, which say what the calls did: its files' names, down to their counts.
    .style(|s| s.gap(4.0).min_width(0.0).flex_shrink(16.0_f32));
    let to_commands = crate::widgets::tip::tooltip(
        terminal_icon(ui, move || {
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
        dyn_container(move || shown.get().1, |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0)),
        dyn_container(move || one.get(), |name| icon(name, 14.0)),
        // Cut, its words keep their start ("Read 1 file, e…"): some 6 px a letter, up to 96.
        label(move || said.with(|w| w.0.clone())).style(move |s| {
            let least = said.with(|w| (w.0.chars().count() as f64 * 6.0).min(96.0));
            s.text_ellipsis()
                .min_width(least)
                .flex_shrink(1.0_f32)
                .apply_if(said.with(|w| w.0.is_empty()), |s| s.hide())
        }),
        // Where it stands, drawn whole (its words are cut first): words and, when it failed, an icon, never a colour
        // alone.
        h_stack((
            icon("error", 14.0).style(move |s| s.color(t.get().error).apply_if(!failed.get(), |s| s.hide())),
            label(move || said.with(|w| if failed.get() { w.1.clone() } else { format!("\u{b7} {}", w.1) })),
        ))
        .style(move |s| {
            s.gap(4.0).items_center().flex_shrink(0.0_f32).apply_if(said.with(|w| w.1.is_empty()), |s| s.hide())
        }),
        live_view,
        chip_row,
        empty().style(|s| s.flex_grow(1.0_f32)),
        to_commands,
    ))
    // Reached by the keys: Enter and Space are its click (Floem gives a focused view's click those keys).
    .keyboard_navigable()
    .class(crate::accessibility::FocusRow)
    .on_click_stop(move |_| toggle())
    // One quiet row, whatever its step did.
    .style(move |s| {
        look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0).apply_if(!shown.get().0, |s| s.hide())
    });
    // While open, every call's card; else those pinned. Built only for what is shown.
    // A card is of the step at its place in the line when it is drawn: one made again there is another's card.
    let body = dyn_stack(
        move || {
            let (drawn, open) = shown.get();
            if drawn && open { facts.with(|(ks, _)| ks.clone()) } else { pins.get() }
        },
        |k: &(usize, usize)| *k,
        move |(p, n)| {
            let at = create_memo(move |_| parts.with(|ps| ps.get(p).copied()));
            let send = send.clone();
            dyn_container(
                move || at.get(),
                move |a| match a {
                    Some(a) => card(ui, send.clone(), a.tools, n, tick, a.cards).into_any(),
                    None => empty().into_any(),
                },
            )
            .style(|s| s.width_full().min_width(0.0))
        },
    )
    .style(move |s| {
        // Hidden while it holds no card, so the line is one row with no gap under it.
        let (drawn, open) = shown.get();
        let empty = !(drawn && open) && pins.with(Vec::is_empty);
        s.flex_col()
            .gap(6.0)
            .padding_left(if drawn { 20.0 } else { 0.0 })
            .width_full()
            .min_width(0.0)
            .apply_if(empty, |s| s.hide())
    });
    v_stack((head, body)).style(|s| s.gap(6.0).width_full().min_width(0.0))
}

/// What `f` says of the call at `(p, n)` of a line's `parts` (tracked: that step's calls alone), none when it is gone.
fn read<R>(parts: Memo<Vec<Answer>>, (p, n): (usize, usize), f: impl FnOnce(&Tool) -> R) -> Option<R> {
    let a = parts.with_untracked(|ps| ps.get(p).copied())?;
    a.tools.with(|ts| ts.get(n).map(f))
}

/// The terminal icon of a line or a command's card, to its row in the Commands list: reached by the keys as a row is
/// (Enter and Space are its click), its ring the rows'.
fn terminal_icon(ui: Ui, on: impl Fn() + 'static) -> impl IntoView {
    let t = ui.colors;
    container(icon("terminal", 14.0))
        .keyboard_navigable()
        .class(crate::accessibility::FocusRow)
        .on_click_stop(move |_| on())
        .style(move |s| {
            let c = t.get();
            // Inside a row `look::ROW` high.
            s.width(look::H_SM)
                .height(look::H_SM)
                .items_center()
                .justify_center()
                .border_radius(look::R_MD)
                .color(c.icon)
                .cursor(CursorStyle::Pointer)
                .hover(|s| s.background(c.toolbar_hover))
        })
}

/// A chip of a file a line's edits changed: its name and "+N −M"; it opens the agent's compare of it.
fn edit_chip(ui: Ui, send: Send, f: super::diffs::Total) -> impl IntoView {
    let t = ui.colors;
    let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
    let (plus, minus) = super::diffs::counts(f.added, f.removed);
    let tip = format!("Compare {} ({})", calls::chip_words(&f), f.path);
    // Cut, it keeps its icon and its counts (about 7 px a digit at its size, with its gaps, padding and border).
    let least = 36.0 + 7.0 * (plus.chars().count() + minus.chars().count()) as f64;
    crate::widgets::tip::tooltip(
        h_stack((
            icon(if f.created { "new-file" } else { "file" }, 12.0),
            label(move || name.clone()).style(|s| s.text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)),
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
                .min_width(0.0)
                .font_size(look::TEXT_SM)
                .padding_horiz(5.0)
                .border_radius(look::R_SM)
                .background(c.list_hover)
                .color(c.link)
                .cursor(CursorStyle::Pointer)
                .hover(|s| s.background(c.toolbar_hover))
        }),
        move || {
            let tip = tip.clone();
            label(move || tip.clone())
        },
    )
    .style(move |s| s.min_width(least).flex_shrink(1.0_f32))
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
    let title = create_memo(move |_| me.with(|m| (calls::title(&m.name), calls::main_argument(m))));
    let command = create_memo(move |_| me.with(|m| matches!(m.name.as_str(), "run_shell" | "run_steps")));
    let person = create_memo(move |_| me.with(|m| m.name == super::ask_person::TOOL));
    let toggle = move || {
        opened.update(|o| {
            if !o.remove(&n) {
                o.insert(n);
            }
        })
    };
    let to_commands = crate::widgets::tip::tooltip(
        terminal_icon(ui, move || {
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
        dyn_container(move || shown.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0)),
        dyn_container(move || me.with(|m| calls::icon_of(&m.name)), |name| icon(name, 14.0)),
        label(move || title.get().0).style(move |s| s.color(t.get().fg).flex_shrink(0.0_f32)),
        label(move || title.get().1).style(move |s| {
            s.font_size(12.0)
                .text_ellipsis()
                .min_width(0.0)
                .flex_shrink(1.0_f32)
                .apply_if(!person.get(), |s| s.font_family(MONO_FONT.clone()))
        }),
        empty().style(|s| s.flex_grow(1.0_f32)),
        // What the person answered may be long: it is cut like the question, but never a short one ("Skipped"): some
        // 7 px a letter, up to 140.
        label(move || status.get()).style(move |s| {
            let s = s.flex_shrink(0.0_f32).font_size(12.0);
            if !person.get() {
                return s;
            }
            let least = status.with(|w| (w.chars().count() as f64 * 7.0).min(140.0));
            s.flex_shrink(1.0_f32).min_width(least).text_ellipsis().color(t.get().fg)
        }),
        state_icon(ui, st, tick),
        to_commands,
    ))
    .keyboard_navigable()
    .class(crate::accessibility::FocusRow)
    .on_click_stop(move |_| toggle())
    .style(move |s| look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0));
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
    // An edit with its diff, or its diffs, has their paths in place of the chip; an answer's one edit, the diff alone.
    let chip_of = create_memo(move |_| me.with(|m| if m.ok && m.changed() { None } else { Chip::of(m) }));
    let lone = create_memo(move |_| tools.with(|ts| super::diffs::lone(ts)));
    let diff_send = send.clone();
    let media_send = send.clone();
    v_stack((
        // No box: a rule at its left, as the thinking's.
        v_stack((head, bar(ui, me, st, tick), body)).style(move |s| {
            let c = t.get();
            s.width_full()
                .min_width(0.0)
                .gap(look::GAP_SM)
                .padding_left(look::GAP_SM)
                .border_left(1.0)
                .border_color(c.widget_border)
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
    let file = h_stack((icon("file", 14.0), label(move || words.clone()).style(|s| s.font_size(12.0).text_ellipsis())));
    control(t, file, move || {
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
            .border_radius(look::R_SM)
            .background(c.list_hover)
            .color(c.link)
            .max_width_full()
            .hover(|s| s.background(c.toolbar_hover))
    })
}

/// A card opened: what it was asked with, and what it gave. A waiting call's question is the question card's, under
/// it.
fn body(ui: Ui, send: Send, tool: Tool) -> AnyView {
    let t = ui.colors;
    let heading =
        move |words: &'static str| label(move || words).style(move |s| caps(s).font_size(11.0).color(t.get().desc));
    let mut parts: Vec<AnyView> = Vec::new();
    let questions =
        if tool.name == super::ask_person::TOOL { super::ask_person::written(&tool.arguments) } else { String::new() };
    if !questions.is_empty() {
        let words = move |s: floem::style::Style| {
            s.line_height(1.4).color(t.get().fg).text_overflow(TextOverflow::Wrap).max_width_full()
        };
        parts.push(label(move || questions.clone()).style(words).into_any());
    } else if calls::asked(&tool.arguments) != calls::Asked::default() {
        parts.push(heading("Asked with").into_any());
        parts.push(arguments(ui, &tool.name, &tool.arguments));
    }
    if let Some(line) = calls::decided_by(&tool) {
        let said = label(move || line.clone())
            .style(move |s| s.font_size(12.0).color(t.get().desc).text_overflow(TextOverflow::Wrap).max_width_full());
        parts.push(said.into_any());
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
            s.gap(6.0).padding(8.0).width_full().min_width(0.0).border_radius(look::R_MD).background(c.code)
        })
        .into_any()
}

/// What a call of `name` was asked with, as its card and its question show it: each short value on a row, each long
/// one as code in its language, the rest as JSON. Hidden when there is nothing.
pub(super) fn arguments(ui: Ui, name: &str, arguments: &Value) -> AnyView {
    let t = ui.colors;
    let asked = calls::asked(arguments);
    let none = asked == calls::Asked::default();
    let tool = Tool { name: name.to_string(), arguments: arguments.clone(), ..Tool::default() };
    let mut parts: Vec<AnyView> = Vec::new();
    for (k, v) in asked.short {
        parts.push(
            h_stack((
                label(move || k.clone()).style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
                label(move || v.clone()).style(|s| {
                    s.font_family(MONO_FONT.clone()).font_size(12.0).text_overflow(TextOverflow::Wrap).min_width(0.0)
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
    v_stack_from_iter(parts)
        .style(move |s| s.gap(6.0).width_full().min_width(0.0).apply_if(none, |s| s.hide()))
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
                .border_radius(look::R_SM)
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
            let at = h_stack((
                label(move || place.clone()).style(move |s| s.color(t.get().link).flex_shrink(0.0_f32)),
                label(move || text.clone())
                    .style(|s| s.font_family(MONO_FONT.clone()).font_size(12.0).text_ellipsis().min_width(0.0)),
            ));
            control(t, at, move || {
                if l.line > 0 {
                    ui.open_at(&l.path, l.line, &send);
                } else {
                    ui.open(&l.path, &send);
                }
            })
            .style(move |s| s.gap(8.0).min_width(0.0).hover(|s| s.background(t.get().list_hover)))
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
        control(t, label(move || format!("{name}{}", mark())), move || {
            sort.update(|s| {
                *s = Some(match *s {
                    Some((c, false)) if c == i => (i, true),
                    _ => (i, false),
                })
            })
        })
        .style(move |s| bold(s).width(140.0).padding_horiz(6.0).padding_vert(2.0).text_ellipsis())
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
            move || mode.get() == Mode::Hidden && ends(ui).with(|e| e.feet.contains(&id)),
            move || hidden_line(ui, send.clone(), id).into_any(),
        )
    });
}

/// Under the last step of a turn whose calls are hidden: "12 tool calls · Show", the call that runs said live, and
/// Show opens the Commands list. Hidden while the turn made none.
fn hidden_line(ui: Ui, send: Send, id: u64) -> impl IntoView {
    let (t, running) = (ui.colors, ui.running);
    // The turn's steps: the calls of those whose calls all ended (but its last, which may make more) counted once as
    // the thread changes; the others followed, so a call's event reads only the steps it may change.
    let turn = create_memo(move |_| {
        ui.items.with(|l| {
            let Some(at) = l.iter().position(|i| i.id == id) else { return (0, Vec::new()) };
            let steps: Vec<Answer> = l[crate::model::turn_of(l, at)]
                .iter()
                .filter_map(|i| match &i.kind {
                    Kind::Assistant(a) => Some(*a),
                    _ => None,
                })
                .collect();
            let last = steps.len().saturating_sub(1);
            let (mut ended, mut open) = (0, Vec::new());
            for (n, a) in steps.into_iter().enumerate() {
                match a.tools.with_untracked(|ts| (n < last && ts.iter().all(|c| c.done)).then_some(ts.len())) {
                    Some(k) => ended += k,
                    None => open.push(a),
                }
            }
            (ended, open)
        })
    });
    let words = create_memo(move |_| {
        let r = running.get();
        turn.with(|(ended, open)| {
            let (mut n, mut live) = (*ended, None);
            for a in open {
                a.tools.with(|ts| {
                    n += ts.len();
                    if live.is_none() {
                        live = ts.iter().find(|c| calls::state(c, r) == State::Running).map(|c| calls::live(c, 0));
                    }
                });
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
        // The steps that join a line are drawn in it, and take no room of their own (no gap).
        let follower =
            ui.items.with_untracked(|l| l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).nth(1).cloned());
        assert!(!drawn(ui, &follower.expect("a step")));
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
    fn a_call_waiting_is_said_once_by_its_question_in_every_mode_and_by_its_card_until_that_comes() {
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
        // A step of calls only, its call waiting for the person: drawn as a card of its own until the question comes.
        take(json!({"type": "tool_waiting", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        let waits = || {
            let all = ui.items.get_untracked();
            let item = all.iter().rev().find(|i| matches!(i.kind, Kind::Assistant(_))).cloned().expect("a step");
            let Kind::Assistant(a) = item.kind else { unreachable!() };
            (item, a)
        };
        let (item, step) = waits();
        assert!(step.follows.get_untracked(), "a step of calls only joins the line before it");
        assert!(drawn(ui, &item) && draws(ui, step), "no question yet: the call's card says it waits");
        // A question of another call (another subject) does not stand for it.
        take(json!({"type": "ask", "id": 6, "tool": "run_shell", "subject": "rm -rf dist"}));
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            let (item, step) = waits();
            assert!(draws(ui, step) && drawn(ui, &item), "not its question: its card ({m:?})");
        }
        take(json!({"type": "answered", "id": 6, "answer": "no"}));
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "rm -rf build", "title": "Run this?",
                    "arguments": {"command": "rm -rf build", "timeout": 30}}));
        let ask_of = |id: u64| {
            ui.items.with_untracked(|l| {
                l.iter().find_map(|i| match &i.kind {
                    Kind::Ask { id: a, asked, answer } if *a == id => Some((i.clone(), asked.clone(), *answer)),
                    _ => None,
                })
            })
        };
        let (ask, asked, answer) = ask_of(7).expect("the question");
        // The card says what else the call was asked with: the arguments its subject does not say.
        assert_eq!(asked.arguments, json!({"command": "rm -rf build", "timeout": 30}));
        assert_eq!(asked.more(), json!({"timeout": 30}));
        assert_ne!(calls::asked(&asked.more()), calls::Asked::default(), "the arguments' part of the card has rows");
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            // Waiting, the whole card is drawn (an item of its own, never hidden).
            assert!(drawn(ui, &ask), "the question is drawn ({m:?})");
            assert!(answer.with_untracked(Option::is_none) && super::super::ask::leaves_row(None, asked.risk));
            let (item, step) = waits();
            // The question says the call: the step draws no card of it, and (joining the line before it, with
            // nothing of its own) takes no room, so no empty row stands over the question.
            assert!(!draws(ui, step), "the call that waits is not drawn twice ({m:?})");
            assert!(!drawn(ui, &item), "no empty step over the question ({m:?})");
            assert_eq!(calls::groups(&step.tools.get_untracked(), true, step.follows.get_untracked()), [Group::One(0)]);
        }
        // Answered, the question stands for the call no more: while it still waits (its start not come), its card
        // is drawn again, in every mode; a plain Allow of a call not read as risky leaves no row of the question.
        take(json!({"type": "answered", "id": 7, "answer": "yes"}));
        assert!(!super::super::ask::leaves_row(answer.get_untracked().as_deref(), asked.risk));
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            let (item, step) = waits();
            assert!(draws(ui, step) && drawn(ui, &item), "hidden only while its own question waits ({m:?})");
        }
        choose(ui, Mode::Collapsed);
        // It runs: in the line of the step before, which says it once.
        take(json!({"type": "tool_start", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        let (_, step) = waits();
        assert!(!draws(ui, step) && step.tools.with_untracked(|ts| calls::in_line(&ts[0], true)));
        // Another call of the step waits, its question not come yet: the question before is not its own, so its card
        // says it waits.
        take(json!({"type": "tool_waiting", "id": "c3", "name": "run_shell", "subject": "rm -rf dist"}));
        let (item, step) = waits();
        assert!(step.tools.with_untracked(Vec::len) == 2 && draws(ui, step) && drawn(ui, &item));
        choose(ui, Mode::Hidden);
        // Hidden, the first step's line draws nothing (nothing failed), and its step draws no calls.
        let first = ui.items.with_untracked(|l| {
            l.iter().find_map(|i| match i.kind {
                Kind::Assistant(a) => Some(a),
                _ => None,
            })
        });
        assert!(!draws(ui, first.expect("a step")));
    }

    #[test]
    fn a_second_call_like_one_asked_and_answered_has_its_card_while_it_waits_with_no_question_of_its_own() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Cleaning twice."}));
        take(json!({"type": "tool_waiting", "id": "c1", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "rm -rf build"}));
        let step = || match nth_step(ui, 0).kind {
            Kind::Assistant(a) => a,
            _ => unreachable!(),
        };
        assert!(!draws(ui, step()), "its own question, not answered, says it");
        take(json!({"type": "answered", "id": 7, "answer": "yes"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "ok": true, "text": "Exit code 0\n"}));
        // The same command again, in the same step, its question not come: the one answered is not its own.
        take(json!({"type": "tool_waiting", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            let (asks, ts) = (asked(ui, step()), step().tools.get_untracked());
            assert!(asks.is_empty(), "an answered question stands for no call ({m:?})");
            assert!(!calls::asked_for(&ts[1], true, &asks), "{m:?}");
            assert!(draws(ui, step()) && drawn(ui, &nth_step(ui, 0)), "its card says it waits ({m:?})");
        }
        // Its own question comes: said once again, by the question.
        take(json!({"type": "ask", "id": 8, "tool": "run_shell", "subject": "rm -rf build"}));
        assert_eq!(asked(ui, step()), [("run_shell".to_string(), "rm -rf build".to_string())]);
        let ts = step().tools.get_untracked();
        assert!(calls::asked_for(&ts[1], true, &asked(ui, step())));
    }

    #[test]
    fn a_turns_first_step_of_no_words_whose_only_call_waits_takes_no_room_over_its_question_but_hidden() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "quiet ask", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "tool_waiting", "id": "c1", "name": "run_shell", "subject": "sleep 6; echo asked"}));
        let step = || nth_step(ui, 0);
        let Kind::Assistant(a) = step().kind else { unreachable!() };
        assert!(!a.follows.get_untracked(), "the turn's first step leads its own line");
        assert!(ends(ui).with_untracked(|e| e.feet.contains(&step().id)), "the turn's foot while it runs");
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            assert!(drawn(ui, &step()), "no question yet: the call's card ({m:?})");
        }
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "sleep 6; echo asked"}));
        for m in [Mode::Collapsed, Mode::Expanded] {
            choose(ui, m);
            assert!(!draws(ui, a), "the question says the call ({m:?})");
            assert!(!drawn(ui, &step()), "no empty step and gap over the question ({m:?})");
        }
        // Hidden, the foot has the line of the turn's calls under it: not empty.
        choose(ui, Mode::Hidden);
        assert!(!draws(ui, a) && drawn(ui, &step()));
        // Allowed, the call runs in the step's line: drawn in every mode.
        take(json!({"type": "answered", "id": 7, "answer": "yes"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "sleep 6; echo asked"}));
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            choose(ui, m);
            assert!(drawn(ui, &step()), "running ({m:?})");
        }
    }

    /// The thread's step at its `n`-th answer.
    fn nth_step(ui: Ui, n: usize) -> Item {
        ui.items
            .with_untracked(|l| l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).nth(n).cloned())
            .expect("a step")
    }

    #[test]
    fn a_turn_stopped_in_a_step_of_calls_only_has_what_is_under_a_turn_under_that_step_live_and_read_back() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Reading the cart."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "cart.rs"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "read_file", "ok": true, "text": "a"}));
        take(json!({"type": "step_end"}));
        // A step of calls only: an edit, then a command the person stops.
        take(json!({"type": "tool_start", "id": "c2", "name": "edit_file", "subject": "cart.rs"}));
        take(json!({"type": "tool_end", "id": "c2", "name": "edit_file", "ok": true, "text": "Edited."}));
        take(json!({"type": "tool_start", "id": "c3", "name": "run_shell", "subject": "cargo test"}));
        let follower = nth_step(ui, 1);
        let Kind::Assistant(a) = &follower.kind else { panic!("a step") };
        assert!(a.follows.get_untracked(), "its calls join the line before it");
        assert!(!drawn(ui, &follower), "while the turn runs it takes no room");
        take(json!({"type": "turn_end", "ok": false, "stopped": true}));
        // Over (not well: no usage is set), the files it changed and its rating are under it, so it is drawn.
        let at = |ui: Ui| {
            let f = nth_step(ui, 1);
            let l = ui.items.get_untracked();
            (
                drawn(ui, &f),
                super::super::diffs::last_answer(&l, f.id, false),
                super::super::rating::last_of_turn(&l, f.id),
            )
        };
        assert_eq!(at(ui), (true, true, true));
        // Read back after a restart: the same.
        let kept = |text: &str, id: &str, name: &str| json!({"role": "assistant", "text": text, "tool_calls": [{"id": id, "name": name, "done": true, "ok": true}]});
        let mut last = kept("", "c2", "edit_file");
        last["ended"] = json!("stopped");
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "go", "q": 1}, kept("Reading the cart.", "c1", "read_file"), last,
        ]}));
        assert!(matches!(&nth_step(ui, 1).kind, Kind::Assistant(a) if a.follows.get_untracked()));
        assert_eq!(at(ui), (true, true, true));
    }

    #[test]
    fn hidden_a_step_draws_a_sub_agents_line_only_when_it_failed_was_not_allowed_or_waits() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Asking a helper."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "a.rs"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "read_file", "ok": true, "text": "a"}));
        take(json!({"type": "step_end"}));
        // A step of calls only whose one call is a sub-agent's.
        take(json!({"type": "tool_start", "id": "t1", "name": "task", "subject": "survey"}));
        choose(ui, Mode::Hidden);
        let follower = nth_step(ui, 1);
        let Kind::Assistant(a) = follower.kind.clone() else { panic!("a step") };
        let set = |status: &str, done: bool, ok: bool| {
            a.tools.update(|ts| {
                ts[0].status = status.into();
                ts[0].done = done;
                ts[0].ok = ok;
            })
        };
        for (status, done, ok, shown) in [
            ("running", false, true, false),
            ("done", true, true, false),
            ("skipped", true, false, false),
            ("failed", true, false, true),
            ("denied", true, false, true),
            ("waiting", false, true, true),
        ] {
            set(status, done, ok);
            // What the step draws is what it shows: no empty room for a line that is not drawn.
            assert_eq!((draws(ui, a), drawn(ui, &follower)), (shown, shown), "{status}");
        }
        // Collapsed, a sub-agent's line is drawn whatever it did.
        set("done", true, true);
        choose(ui, Mode::Collapsed);
        assert!(draws(ui, a) && drawn(ui, &follower));
    }

    #[test]
    fn a_step_of_calls_only_after_a_step_of_sub_agents_only_leads_its_own_line_and_pins_its_failures() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Asking a helper."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "t1", "name": "task", "subject": "survey"}));
        take(json!({"type": "tool_end", "id": "t1", "name": "task", "ok": true, "text": "found it"}));
        take(json!({"type": "step_end"}));
        // Two steps of calls only: a read, then an edit that fails.
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "a.rs"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "read_file", "ok": true, "text": "a"}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c2", "name": "edit_file", "subject": "a.rs"}));
        take(json!({"type": "tool_end", "id": "c2", "name": "edit_file", "ok": false, "text": "no match"}));
        take(json!({"type": "text", "delta": "Done."}));
        take(json!({"type": "turn_end", "ok": true}));
        let ids = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        // The sub-agent's step has no line to join: the read leads one, and the edit joins it.
        let live =
            vec![(ids(&["t1"]), false, 0), (ids(&["c1"]), false, 1), (ids(&["c2"]), true, 0), (ids(&[]), false, 0)];
        assert_eq!(lines(ui), live);
        let check = |ui: Ui| {
            let lead = nth_step(ui, 1);
            let Kind::Assistant(a) = lead.kind.clone() else { panic!("a step") };
            assert_eq!(calls::groups(&a.tools.get_untracked(), false, a.follows.get_untracked()), [Group::Line]);
            for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
                choose(ui, m);
                // Its line (or, hidden, the failure pinned under it) is drawn, and the failed edit is pinned.
                assert!(draws(ui, a) && drawn(ui, &lead), "the line is drawn ({m:?})");
                let mut states: Vec<State> =
                    a.tools.with_untracked(|ts| ts.iter().map(|t| calls::state(t, false)).collect());
                a.joined.with_untracked(|j| {
                    j.iter().for_each(|b| {
                        b.tools.with_untracked(|ts| states.extend(ts.iter().map(|t| calls::state(t, false))))
                    })
                });
                assert_eq!(calls::pinned_of(&states, calls::shows(m, None).0), [1], "the edit is pinned ({m:?})");
            }
            choose(ui, Mode::Collapsed);
        };
        check(ui);
        // Read back after a restart: the same.
        let kept = |text: &str, id: &str, name: &str, ok: bool| json!({"role": "assistant", "text": text, "tool_calls": [{"id": id, "name": name, "done": true, "ok": ok}]});
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "go", "q": 1}, kept("Asking a helper.", "t1", "task", true),
            kept("", "c1", "read_file", true), kept("", "c2", "edit_file", false), {"role": "assistant", "text": "Done."},
        ]}));
        assert_eq!(lines(ui), live);
        check(ui);
    }

    #[test]
    fn hidden_a_step_of_calls_only_that_leads_a_line_takes_no_room_unless_it_pins_a_call_or_ends_the_turn() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        // The turn begins with calls and no words: a line of their own, then a step with words.
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "a.rs"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "read_file", "ok": true, "text": "a"}));
        take(json!({"type": "step_end"}));
        let lead = nth_step(ui, 0);
        let Kind::Assistant(a) = lead.kind.clone() else { panic!("a step") };
        assert!(!a.follows.get_untracked());
        choose(ui, Mode::Hidden);
        assert!(drawn(ui, &lead), "the turn's last step so far: the line under the turn is under it");
        take(json!({"type": "text", "delta": "Read it."}));
        assert!(!drawn(ui, &lead), "hidden, its line is not drawn and pins nothing: no empty row");
        // In the other modes its line is drawn.
        for m in [Mode::Collapsed, Mode::Expanded] {
            choose(ui, m);
            assert!(drawn(ui, &lead), "{m:?}");
        }
        // Hidden, a call of it that failed is pinned: drawn.
        choose(ui, Mode::Hidden);
        a.tools.update(|ts| ts[0].ok = false);
        assert!(drawn(ui, &lead));
    }

    #[test]
    fn a_turns_lines_are_the_same_live_and_read_back_with_an_approval_and_a_notice_in_it() {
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
        // A step of calls only, its call asked about and allowed.
        take(json!({"type": "tool_waiting", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "rm -rf build", "question": "Run this?"}));
        take(json!({"type": "tool_start", "id": "c2", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "tool_end", "id": "c2", "name": "run_shell", "ok": true, "text": "Exit code 0\n"}));
        take(json!({"type": "step_end"}));
        // A notice between two steps, then a step of calls only after the question and the notice.
        take(json!({"type": "notice", "text": "The context was compacted."}));
        take(json!({"type": "tool_start", "id": "c3", "name": "grep", "subject": "x"}));
        take(json!({"type": "tool_end", "id": "c3", "name": "grep", "ok": true, "text": "a"}));
        take(json!({"type": "turn_end", "ok": true}));
        let ids = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        let live = lines(ui);
        assert!(ui.items.with_untracked(|l| l.iter().any(|i| matches!(i.kind, Kind::Ask { .. }))));
        assert_eq!(live, [(ids(&["c1"]), false, 2), (ids(&["c2"]), true, 0), (ids(&["c3"]), true, 0)]);
        // Read back (the question and the notice are not kept): the same lines.
        let kept = |text: &str, id: &str| json!({"role": "assistant", "text": text, "tool_calls": [{"id": id, "name": "run_shell", "done": true, "ok": true}]});
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "go", "q": 1}, kept("Cleaning.", "c1"), kept("", "c2"), kept("", "c3"),
        ]}));
        assert_eq!(lines(ui), live);
    }

    /// `Ends` worked out in one walk says what each step's own walk said: its turn's last step once it is over
    /// (`diffs::last_answer`, `rating::last_of_turn`), and its turn's last step drawn as a step of its own.
    #[test]
    fn the_ends_of_the_threads_turns_are_what_each_steps_walk_would_say() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        let check = |busy: bool| {
            let ends = ui.items.with_untracked(|l| Ends::of(l, busy));
            ui.items.with_untracked(|l| {
                for (at, i) in l.iter().enumerate() {
                    let Kind::Assistant(a) = &i.kind else { continue };
                    let files = super::super::diffs::last_answer(l, i.id, busy);
                    let last = super::super::rating::last_of_turn(l, i.id);
                    assert_eq!(ends.files.contains(&i.id), files, "files {at} (busy {busy})");
                    assert_eq!(ends.last.contains(&i.id), last, "last {at} (busy {busy})");
                    assert_eq!(ends.under.contains(&i.id), files || (!busy && last), "under {at} (busy {busy})");
                    let lead = |i: &Item| matches!(&i.kind, Kind::Assistant(a) if !a.follows.get_untracked());
                    let foot =
                        !a.follows.get_untracked() && !l[at + 1..crate::model::turn_of(l, at).end].iter().any(lead);
                    assert_eq!(ends.feet.contains(&i.id), foot, "foot {at}");
                }
            });
            ends
        };
        let turn = |q: u64, last: &str| {
            take(json!({"type": "user", "text": "go", "q": q}));
            take(json!({"type": "turn_start"}));
            take(json!({"type": "text", "delta": "Reading."}));
            take(json!({"type": "step_end"}));
            take(json!({"type": "tool_start", "id": format!("{q}a"), "name": "read_file", "subject": "a.rs"}));
            take(json!({"type": "tool_end", "id": format!("{q}a"), "name": "read_file", "ok": true, "text": "a"}));
            take(json!({"type": "step_end"}));
            take(json!({"type": "tool_start", "id": format!("{q}b"), "name": "grep", "subject": "x"}));
            take(json!({"type": "tool_end", "id": format!("{q}b"), "name": "grep", "ok": true, "text": "a"}));
            take(json!({"type": "step_end"}));
            if !last.is_empty() {
                take(json!({"type": "text", "delta": last}));
            }
        };
        turn(1, "");
        take(json!({"type": "turn_end", "ok": true}));
        let ended = check(false);
        assert_eq!((ended.under.len(), ended.feet.len()), (1, 1), "the calls-only step, and the step it joins");
        turn(2, "Done.");
        check(true);
        take(json!({"type": "turn_end", "ok": true}));
        assert_eq!(check(false).under.len(), 2);
        take(json!({"type": "user", "text": "next", "q": 3}));
        check(true);
        // A turn begun by a note of Code Arena's own that no question counts (a numbered one begins its own): its files are under its own last step, the rating under the
        // last step before the next request.
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Noted."}));
        take(json!({"type": "turn_end", "ok": true}));
        take(json!({"type": "user", "text": "(Code Arena: job 1 ended)", "note": true}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "On it."}));
        check(true);
        take(json!({"type": "turn_end", "ok": true}));
        let ended = check(false);
        assert!(ended.files.len() > ended.last.len(), "the note's turn ends a turn's files, not its rating");
    }
}
