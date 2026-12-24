//! An edit's diff under its call, and the answer's "N files changed", as VS Code's chat shows what an edit did.
//!
//! Under each edit that wrote its file: "Changes to PATH" with a chevron (open while the turn runs), "new file"
//! when the edit made it, and its "+N −M". Opened, it lists the changed lines with three around them, each with its
//! number in the old and the new text (the new one opens the file at that line), a "⋮" where lines are skipped,
//! removed lines red and added ones green, and "… N more changed lines" when the session listed only the first.
//! The path opens the file at its first change. An answer whose one call is an edit that went well shows only the
//! diff, not the call's card.
//!
//! Under a change of several files: "N files" with its totals, closed, and opened a row for each file, which opens to
//! its lines the same way ("a.rs → b.rs" for one that moved too), then how many more files it changed.
//!
//! Under a finished answer that edited files: "N files changed" with the totals, each file once with its own, and
//! a file opens the agent's compare of it (the Changes view's), else the file at its first change. What the session
//! says of a diff is in `model::EditDiff`; the driver works it out as the edit ends. Neither is boxed: each is a
//! quiet row, as a step's line, with what it opens to under it.

use floem::reactive::{Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, dyn_container, empty, h_stack, label, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::Value;

use super::control;
use super::slots::{self, ItemSlot};
use crate::icons::icon;
use crate::model::{DiffLine, EditDiff, Item, Kind, Several, Tool};
use crate::state::{Send, Ui};
use crate::widgets::MONO_FONT;
use crate::widgets::look;

/// The most rows of a diff drawn (the session lists at most 200 changed lines and those around them).
const MOST_ROWS: usize = 600;

/// A row of a diff as it is drawn: a line, or the mark where lines are skipped.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Line(DiffLine),
    Gap,
}

/// A diff's rows: its lines, with a gap between two whose numbers do not follow each other (lines skipped).
pub fn rows(d: &EditDiff) -> Vec<Row> {
    let mut out = Vec::with_capacity(d.lines.len() + 4);
    let mut last: Option<(usize, usize)> = None;
    for l in &d.lines {
        // Lines left out where nobody knows their numbers.
        if l.op == '…' {
            out.push(Row::Gap);
            continue;
        }
        if let Some((old, new)) = last {
            let follows = (l.old == 0 || old == 0 || l.old == old + 1) && (l.new == 0 || new == 0 || l.new == new + 1);
            if !follows {
                out.push(Row::Gap);
            }
        }
        // A side the line is not in keeps the number before it, so the next line of that side is read against it.
        let (prev_old, prev_new) = last.unwrap_or((0, 0));
        last = Some((if l.old > 0 { l.old } else { prev_old }, if l.new > 0 { l.new } else { prev_new }));
        out.push(Row::Line(l.clone()));
    }
    out
}

/// The line of the new text a diff's first change is at (1 when it says none): a removed line's is that of the
/// line after it.
pub fn first_line(d: &EditDiff) -> usize {
    let Some(at) = d.lines.iter().position(|l| l.op != ' ') else { return 1 };
    let line = d.lines[at..].iter().find(|l| l.new > 0).map(|l| l.new);
    let before = d.lines[..at].iter().rev().find(|l| l.new > 0).map(|l| l.new + 1);
    line.or(before).unwrap_or(1).max(1)
}

/// "+N −M", as VS Code's chat counts an edit's lines.
pub fn counts(added: usize, removed: usize) -> (String, String) {
    (format!("+{added}"), format!("\u{2212}{removed}"))
}

/// "… N more changed lines".
pub fn more_line(n: usize) -> String {
    if n == 1 { "\u{2026} 1 more changed line".into() } else { format!("\u{2026} {n} more changed lines") }
}

/// "N files changed".
pub fn files_line(n: usize) -> String {
    if n == 1 { "1 file changed".into() } else { format!("{n} files changed") }
}

/// A file an answer changed: its path, its lines added and removed by all its edits, whether an edit made it, and
/// the line of its first change.
#[derive(Clone, Debug, PartialEq)]
pub struct Total {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub created: bool,
    pub first: usize,
    /// Not all of its lines are counted: they are not said (it may hold secrets, or is too big).
    pub uncounted: bool,
}

/// The files an answer's edits changed, each once in the order first edited.
pub fn totals<'a>(tools: impl IntoIterator<Item = &'a Tool>) -> Vec<Total> {
    totals_of(tools.into_iter().filter(|t| t.ok).flat_map(Tool::diffs))
}

/// The files edits' diffs changed, each once in the order first edited, by the name it has after them.
pub fn totals_of<'a>(diffs: impl IntoIterator<Item = &'a EditDiff>) -> Vec<Total> {
    let mut out: Vec<Total> = Vec::new();
    for d in diffs {
        let known = |out: &[Total], path: &str| out.iter().position(|f| f.path == path);
        let at = known(&out, &d.path).or_else(|| known(&out, d.from.as_deref()?));
        match at.map(|i| &mut out[i]) {
            Some(f) => {
                f.path.clone_from(&d.path);
                f.uncounted |= d.named;
                f.added += d.added;
                f.removed += d.removed;
            }
            None => out.push(Total {
                path: d.path.clone(),
                added: d.added,
                removed: d.removed,
                created: d.created,
                first: first_line(d),
                uncounted: d.named,
            }),
        }
    }
    out
}

/// Whether an answer's one call is an edit that went well: it shows only its diff.
pub fn lone(tools: &[Tool]) -> bool {
    matches!(tools, [t] if t.done && t.ok && t.diff.is_some())
}

/// A path's file name, and the folder it is in (empty: at the root).
fn split(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name.to_string(), dir.to_string()),
        None => (path.to_string(), String::new()),
    }
}

/// The "+N −M" of a file or an edit, green and red.
fn count_labels(ui: Ui, added: usize, removed: usize) -> impl IntoView {
    let t = ui.colors;
    let (plus, minus) = counts(added, removed);
    h_stack((
        label(move || plus.clone()).style(move |s| s.color(t.get().added_fg)),
        label(move || minus.clone()).style(move |s| s.color(t.get().removed_fg)),
    ))
    .style(|s| s.gap(4.0).font_size(12.0).flex_shrink(0.0_f32).selectable(false))
}

/// The diff under a call: none when it has none. Its chevron is the person's, else open while the turn runs.
pub(super) fn under(ui: Ui, send: Send, me: Memo<Tool>) -> impl IntoView {
    let of = create_memo(move |_| me.with(|m| if m.ok { (m.diff.clone(), m.several.clone()) } else { (None, None) }));
    dyn_container(
        move || of.get(),
        move |of| match of {
            (Some(d), _) => change(ui, send.clone(), d, None).into_any(),
            (None, Some(s)) => several(ui, send.clone(), s).into_any(),
            (None, None) => empty().into_any(),
        },
    )
    .style(|s| s.width_full().min_width(0.0))
}

/// "N files".
fn files_word(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

/// "N not counted", after the totals of files whose lines are not all said; empty when they are.
fn uncounted_words(n: usize) -> String {
    if n == 0 { String::new() } else { format!("{n} not counted") }
}

/// What opened files that have no line to show say.
fn no_lines(d: &EditDiff) -> Option<&'static str> {
    if d.named {
        Some("Its lines are not shown: it may hold secrets, or is too big.")
    } else {
        (d.lines.is_empty() && d.more == 0).then_some("No line changes.")
    }
}

/// How a change of several files is taken back, under its files: one of them alone would break the rest.
const TAKE_BACK: &str = "To take it back, rewind to before its request: all of its files go back together.";

/// A change of several files: how many and their totals, and opened a row for each.
fn several(ui: Ui, send: Send, all: std::rc::Rc<Several>) -> impl IntoView {
    let t = ui.colors;
    let open = floem::reactive::create_rw_signal(false);
    let files = files_word(all.files.len() + all.more);
    let sum = |of: fn(&EditDiff) -> usize| all.files.iter().map(|d| of(d)).sum::<usize>();
    let (added, removed) = (sum(|d| d.added), sum(|d| d.removed));
    let uncounted = uncounted_words(all.uncounted());
    let quiet = move |s: floem::style::Style| s.color(t.get().desc).font_size(12.0).min_width(0.0);
    let head = h_stack((
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        label(|| "Changes to").style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
        label(move || files.clone()).style(move |s| s.color(t.get().fg).flex_shrink(0.0_f32)),
        empty().style(|s| s.flex_grow(1.0_f32)),
        label(move || uncounted.clone()).style(move |s| quiet(s).text_ellipsis()),
        count_labels(ui, added, removed),
    ));
    let head = control(t, head, move || open.update(|o| *o = !*o))
        .style(move |s| look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0));
    let list = dyn_container(
        move || open.get(),
        move |o| {
            if !o {
                return empty().into_any();
            }
            let one = |d: &std::rc::Rc<EditDiff>| change(ui, send.clone(), d.clone(), Some(false)).into_any();
            let mut rows: Vec<AnyView> = all.files.iter().map(one).collect();
            let more = (all.more > 0).then(|| format!("\u{2026} and {} more", files_word(all.more)));
            for words in more.into_iter().chain([TAKE_BACK.to_string()]) {
                rows.push(
                    label(move || words.clone())
                        .style(move |s| quiet(s).padding(4.0).text_overflow(TextOverflow::Wrap))
                        .into_any(),
                );
            }
            v_stack_from_iter(rows).style(|s| s.width_full().min_width(0.0).padding_left(16.0)).into_any()
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    v_stack((head, list)).style(|s| s.width_full().min_width(0.0).gap(look::GAP_SM))
}

/// One edit's "Changes to PATH" and, opened, its lines. `at_first`: whether it is open before the person says (none:
/// while the turn runs); one of several files has its path alone, as it is under "Changes to N files".
fn change(ui: Ui, send: Send, d: std::rc::Rc<EditDiff>, at_first: Option<bool>) -> impl IntoView {
    let t = ui.colors;
    let running = ui.running;
    let chosen: RwSignal<Option<bool>> = floem::reactive::create_rw_signal(None);
    let open = create_memo(move |_| chosen.get().or(at_first).unwrap_or_else(|| running.get()));
    let path = match &d.from {
        Some(from) => format!("{from} \u{2192} {}", d.path),
        None => d.path.clone(),
    };
    let first = first_line(&d);
    let named = d.named;
    let created = d.created;
    let link_send = send.clone();
    let head = h_stack((
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        label(|| "Changes to")
            .style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32).apply_if(at_first.is_some(), |s| s.hide())),
        control(t, label(move || path.clone()), {
            let path = d.path.clone();
            move || ui.open_at(&path, first, &link_send)
        })
        .style(move |s| {
            let c = t.get();
            s.font_family(MONO_FONT.clone())
                .font_size(12.0)
                .color(c.link)
                .text_ellipsis()
                .min_width(0.0)
                .flex_shrink(1.0_f32)
                .hover(|s| s.color(c.link_active))
        }),
        label(|| "new file").style(move |s| {
            let c = t.get();
            s.font_size(11.0)
                .padding_horiz(4.0)
                .border(1.0)
                .border_radius(look::R_SM)
                .border_color(c.widget_border)
                .color(c.desc)
                .flex_shrink(0.0_f32)
                .apply_if(!created, |s| s.hide())
        }),
        empty().style(|s| s.flex_grow(1.0_f32)),
        count_labels(ui, d.added, d.removed).style(move |s| s.apply_if(named, |s| s.hide())),
    ));
    let head = control(t, head, move || chosen.set(Some(!open.get_untracked())))
        .style(move |s| look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0));
    let body = dyn_container(
        move || open.get(),
        move |o| match no_lines(&d) {
            _ if !o => empty().into_any(),
            Some(words) if at_first.is_some() => label(move || words)
                .style(move |s| s.padding(4.0).font_size(12.0).color(t.get().desc).text_overflow(TextOverflow::Wrap))
                .into_any(),
            _ => lines(ui, send.clone(), &d, false).into_any(),
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    // No box: a quiet row, as a step's line, and its lines on the editor's background.
    v_stack((head, body)).style(|s| s.width_full().min_width(0.0).gap(look::GAP_SM))
}

/// A diff's lines: numbers in the old and the new text (no room for them where none is known), its mark, and its
/// text; red removed, green added. With `whole` a long line goes on under itself, else it ends in "…".
pub(super) fn lines(ui: Ui, send: Send, d: &EditDiff, whole: bool) -> impl IntoView + use<> {
    let t = ui.colors;
    let path = d.path.clone();
    let how = Shown { whole, numbered: d.lines.iter().any(|l| l.old > 0 || l.new > 0) };
    let mut views: Vec<AnyView> = Vec::new();
    let mut all = rows(d);
    // Rows past the most drawn are counted with those the session did not list.
    let past = all.split_off(all.len().min(MOST_ROWS));
    let undrawn = past.iter().filter(|r| matches!(r, Row::Line(l) if l.op != ' ')).count();
    for r in all {
        views.push(match r {
            Row::Gap => label(|| "\u{22ee}")
                .style(move |s| s.padding_left(30.0).height(18.0).color(t.get().line_number).selectable(false))
                .into_any(),
            Row::Line(l) => line(ui, send.clone(), &path, l, how).into_any(),
        });
    }
    if d.more + undrawn > 0 {
        let more = more_line(d.more + undrawn);
        views.push(label(move || more.clone()).style(move |s| s.padding(6.0).color(t.get().desc)).into_any());
    }
    v_stack_from_iter(views).style(move |s| {
        let c = t.get();
        s.width_full()
            .min_width(0.0)
            .padding_vert(4.0)
            .border_radius(look::R_MD)
            .background(c.editor_bg)
            .font_family(MONO_FONT.clone())
            .font_size(12.0)
    })
}

/// How a diff's lines are shown.
#[derive(Clone, Copy)]
struct Shown {
    whole: bool,
    numbered: bool,
}

/// One line of a diff.
fn line(ui: Ui, send: Send, path: &str, l: DiffLine, how: Shown) -> impl IntoView {
    let t = ui.colors;
    let number = move |n: usize| {
        label(move || if n > 0 { n.to_string() } else { String::new() }).style(move |s| {
            s.width(36.0)
                .justify_end()
                .padding_right(6.0)
                .flex_shrink(0.0_f32)
                .color(t.get().line_number)
                .apply_if(!how.numbered, |s| s.hide())
        })
    };
    let new = l.new;
    let path = path.to_string();
    let op = l.op;
    let mark = match op {
        '-' => "-",
        '+' => "+",
        _ => " ",
    };
    let text = l.text.replace('\t', "    ");
    h_stack((
        number(l.old).style(|s| s.selectable(false)),
        number(new)
            .on_click_stop(move |_| {
                if new > 0 {
                    ui.open_at(&path, new, &send);
                }
            })
            .style(move |s| s.selectable(false).apply_if(new > 0, |s| s.cursor(CursorStyle::Pointer))),
        label(move || mark).style(|s| s.width(14.0).flex_shrink(0.0_f32).selectable(false)),
        label(move || text.clone()).style(move |s| {
            let s = s.min_width(0.0).flex_shrink(1.0_f32);
            if how.whole { s.text_overflow(TextOverflow::Wrap) } else { s.text_ellipsis() }
        }),
    ))
    .style(move |s| {
        let c = t.get();
        let bg = match op {
            '-' => c.diff_removed,
            '+' => c.diff_added,
            _ => floem::peniko::Color::TRANSPARENT,
        };
        let s = s.width_full().min_width(0.0).background(bg).color(c.editor_fg);
        if how.whole { s.min_height(18.0).line_height(1.5).items_start() } else { s.height(18.0).items_center() }
    })
}

/// What an item of the thread is to a turn: a request begins one, an answer is part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Request,
    Answer,
    Other,
}

/// The items of the turn whose answer is at `at`, when it is the turn's last answer (the one "N files changed" is
/// under); none for an answer before it. A turn runs from after its request to the next request.
pub fn turn_span(marks: &[Mark], at: usize) -> Option<std::ops::Range<usize>> {
    if marks.get(at) != Some(&Mark::Answer) {
        return None;
    }
    let start = marks[..at].iter().rposition(|m| *m == Mark::Request).map(|r| r + 1).unwrap_or(0);
    let end = marks[at..].iter().position(|m| *m == Mark::Request).map(|r| at + r).unwrap_or(marks.len());
    let last = (start..end).rev().find(|i| marks[*i] == Mark::Answer)?;
    (last == at).then_some(start..end)
}

/// Whether the answer at `id` is the last of its turn ([`crate::model::turn_of`]: a message read meanwhile is within
/// it), of a turn that is over: not the last one while a turn runs (`busy`). The thread works it out for all its
/// steps in one walk (`tools::Ends::files`); this is what that walk must say of each.
#[cfg(test)]
pub(super) fn last_answer(items: &[Item], id: u64, busy: bool) -> bool {
    let Some(at) = items.iter().position(|i| i.id == id) else { return false };
    let turn = crate::model::turn_of(items, at);
    matches!(items[at].kind, Kind::Assistant(_))
        && !items[at + 1..turn.end].iter().any(|i| matches!(i.kind, Kind::Assistant(_)))
        && (!busy || turn.end < items.len())
}

/// Under a turn's last answer, once the turn is over: the files its edits changed.
fn changed(ui: Ui, send: Send, item: &Item) -> AnyView {
    if !matches!(item.kind, Kind::Assistant(_)) {
        return empty().into_any();
    }
    let t = ui.colors;
    let id = item.id;
    let running = ui.running;
    let items = ui.items;
    let files = create_memo(move |_| {
        let busy = running.get();
        items.with(|l| {
            let mark = |i: &Item| match i.kind {
                _ if i.begins_turn() => Mark::Request,
                Kind::Assistant(_) => Mark::Answer,
                _ => Mark::Other,
            };
            let marks: Vec<Mark> = l.iter().map(mark).collect();
            let Some(span) = l.iter().position(|i| i.id == id).and_then(|at| turn_span(&marks, at)) else {
                return (Vec::new(), 0);
            };
            if busy && span.end == l.len() {
                return (Vec::new(), 0);
            }
            let mut all: Vec<Tool> = Vec::new();
            for i in &l[span] {
                if let Kind::Assistant(a) = &i.kind {
                    a.tools.with(|ts| all.extend(ts.iter().filter(|t| t.changed()).cloned()));
                }
            }
            (
                totals(&all),
                all.iter().filter(|t| t.ok).filter_map(|t| t.several.as_ref()).map(|s| s.more).sum::<usize>(),
            )
        })
    });
    let open: RwSignal<bool> = floem::reactive::create_rw_signal(true);
    let head = h_stack((
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        label(move || files.with(|(f, more)| files_line(f.len() + more))),
        dyn_container(
            move || files.with(|(f, _)| (f.iter().map(|f| f.added).sum::<usize>(), f.iter().map(|f| f.removed).sum())),
            move |(a, r)| count_labels(ui, a, r).into_any(),
        ),
        label(move || files.with(|(f, more)| uncounted_words(more + f.iter().filter(|f| f.uncounted).count())))
            .style(move |s| s.color(t.get().desc).font_size(12.0).text_ellipsis().min_width(0.0)),
    ));
    let head = control(t, head, move || open.update(|o| *o = !*o))
        .style(move |s| look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0));
    let list = dyn_container(
        move || (open.get(), files.get()),
        move |(o, (fs, more))| {
            if !o {
                return empty().into_any();
            }
            let mut rows: Vec<AnyView> = fs.into_iter().map(|f| file_row(ui, send.clone(), f).into_any()).collect();
            if more > 0 {
                let words = format!("\u{2026} and {} more", files_word(more));
                let look = move |s: floem::style::Style| s.padding_left(26.0).color(t.get().desc).font_size(12.0);
                rows.push(label(move || words.clone()).style(look).into_any());
            }
            v_stack_from_iter(rows).style(|s| s.width_full().padding_bottom(4.0)).into_any()
        },
    )
    .style(|s| s.width_full());
    // No box: a quiet row, as a step's line, with its files under it.
    v_stack((head, list))
        .style(move |s| {
            s.width_full().min_width(0.0).margin_top(8.0).apply_if(files.with(|(f, _)| f.is_empty()), |s| s.hide())
        })
        .into_any()
}

/// A file of "N files changed": its name, its folder, "new file", its counts; it opens the agent's compare of it.
fn file_row(ui: Ui, send: Send, f: Total) -> impl IntoView {
    let t = ui.colors;
    let (name, dir) = split(&f.path);
    let path = f.path.clone();
    let first = f.first;
    let created = f.created;
    let unknown = f.uncounted && f.added + f.removed == 0;
    let file = h_stack((
        icon(if created { "new-file" } else { "file" }, 14.0),
        label(move || name.clone()).style(move |s| s.color(t.get().fg).flex_shrink(0.0_f32)),
        label(move || dir.clone()).style(move |s| s.color(t.get().desc).font_size(12.0).text_ellipsis().min_width(0.0)),
        empty().style(|s| s.flex_grow(1.0_f32)),
        count_labels(ui, f.added, f.removed).style(move |s| s.apply_if(unknown, |s| s.hide())),
    ));
    control(t, file, move || open_compare(ui, &send, &path, first)).style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .padding_left(26.0)
            .padding_right(look::GAP_SM)
            .padding_vert(2.0)
            .border_radius(look::R_SM)
            .width_full()
            .min_width(0.0)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .hover(|s| s.background(c.list_hover))
    })
}

/// The agent's compare of a file (what it was before the agent's first change in this run, and is now), else the
/// file at its first change.
pub(super) fn open_compare(ui: Ui, send: &Send, path: &str, first: usize) {
    match ui.changes.with_untracked(|cs| cs.iter().find(|c| c.path == path).cloned()) {
        Some(c) => ui.open_changes(&c),
        None => ui.open_at(path, first, send),
    }
}

/// What it adds to the window's registries, once at start: "N files changed" under an answer.
pub fn register(_ui: Ui, _send: &Send) {
    // Built under a turn's last answer only, once that turn is over (the running turn's steps build none).
    slots::add_item(ItemSlot::AnswerFoot, "files-changed", 10, |ui, send, item| {
        let (id, item) = (item.id, item.clone());
        slots::when(
            move || super::tools::ends(ui).with(|e| e.files.contains(&id)),
            move || changed(ui, send.clone(), &item),
        )
    });
}

/// The session's messages are read by the calls' cards (`tools.rs`), whose calls carry their diffs: none is
/// taken here.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn l(op: char, old: usize, new: usize) -> DiffLine {
        DiffLine { op, old, new, text: String::new() }
    }

    fn diff(path: &str, lines: Vec<DiffLine>) -> EditDiff {
        let added = lines.iter().filter(|l| l.op == '+').count();
        let removed = lines.iter().filter(|l| l.op == '-').count();
        EditDiff { path: path.into(), added, removed, lines, ..EditDiff::default() }
    }

    #[test]
    fn lines_that_do_not_follow_each_other_have_a_gap_between_them() {
        let d = diff("a", vec![l(' ', 1, 1), l('-', 2, 0), l('+', 0, 2), l(' ', 3, 3), l(' ', 20, 20), l('+', 0, 21)]);
        let gaps: Vec<usize> = rows(&d).iter().enumerate().filter(|(_, r)| **r == Row::Gap).map(|(i, _)| i).collect();
        assert_eq!(gaps, vec![4]);
        assert_eq!(rows(&diff("a", vec![l('+', 0, 1), l('+', 0, 2)])).len(), 2);
    }

    #[test]
    fn the_first_change_is_its_line_in_the_new_text_and_a_removal_the_line_after_it() {
        assert_eq!(first_line(&diff("a", vec![l(' ', 3, 3), l('-', 4, 0), l('+', 0, 4)])), 4);
        assert_eq!(first_line(&diff("a", vec![l(' ', 3, 3), l('-', 4, 0), l(' ', 5, 4)])), 4);
        assert_eq!(first_line(&diff("a", vec![l('-', 1, 0)])), 1);
        assert_eq!(first_line(&EditDiff::default()), 1);
    }

    #[test]
    fn the_counts_and_the_lines_are_said_as_vs_code_says_them() {
        assert_eq!(counts(3, 1), ("+3".to_string(), "\u{2212}1".to_string()));
        assert_eq!(more_line(1), "\u{2026} 1 more changed line");
        assert_eq!(more_line(7), "\u{2026} 7 more changed lines");
        assert_eq!((files_line(1).as_str(), files_line(2).as_str()), ("1 file changed", "2 files changed"));
        assert_eq!(split("src/a/b.rs"), ("b.rs".to_string(), "src/a".to_string()));
        assert_eq!(split("b.rs"), ("b.rs".to_string(), String::new()));
    }

    fn edit(d: EditDiff, ok: bool) -> Tool {
        Tool { name: "edit_file".into(), done: true, ok, diff: Some(Rc::new(d)), ..Tool::default() }
    }

    #[test]
    fn each_file_is_counted_once_with_all_its_edits_and_a_failed_edit_not_at_all() {
        let a1 = diff("a.rs", vec![l(' ', 9, 9), l('+', 0, 10)]);
        let b = EditDiff { created: true, ..diff("b.rs", vec![l('+', 0, 1), l('+', 0, 2)]) };
        let a2 = diff("a.rs", vec![l('-', 3, 0)]);
        let read = Tool { name: "read_file".into(), done: true, ok: true, ..Tool::default() };
        let tools = vec![edit(a1, true), read, edit(b, true), edit(a2, true), edit(diff("c.rs", vec![]), false)];
        let t = totals(&tools);
        assert_eq!(t.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
        assert_eq!((t[0].added, t[0].removed, t[0].first), (1, 1, 10));
        assert!(t[1].created && !t[0].created);
    }

    fn change_of(files: Vec<EditDiff>, more: usize) -> Tool {
        let several = Some(Rc::new(Several { files: files.into_iter().map(Rc::new).collect(), more }));
        Tool { name: "code_change".into(), done: true, ok: true, several, ..Tool::default() }
    }

    #[test]
    fn a_change_of_several_files_is_counted_by_its_files_and_one_that_moved_by_its_new_name() {
        let edited = edit(diff("car.py", vec![l('+', 0, 1)]), true);
        let moved = EditDiff { from: Some("car.py".into()), ..diff("auto.py", vec![l('-', 1, 0), l('+', 0, 1)]) };
        let env = EditDiff { path: ".env".into(), named: true, ..EditDiff::default() };
        let tools = [edited, change_of(vec![moved, diff("b.py", vec![l('+', 0, 7)]), env], 3)];
        let t = totals(&tools);
        assert_eq!(t.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["auto.py", "b.py", ".env"]);
        assert_eq!((t[0].added, t[0].removed, t[0].uncounted, t[2].uncounted), (2, 1, false, true));
        assert_eq!((files_word(1), files_word(5)), ("1 file".into(), "5 files".into()));
        assert_eq!((uncounted_words(0), uncounted_words(4)), (String::new(), "4 not counted".into()));
        assert!(!lone(&tools[1..]), "its card says the lines left with the old name");
    }

    #[test]
    fn a_file_of_several_that_has_no_line_to_show_says_why() {
        assert_eq!(no_lines(&EditDiff::default()), Some("No line changes."));
        assert!(no_lines(&EditDiff { named: true, ..EditDiff::default() }).is_some_and(|w| w.contains("secrets")));
        assert_eq!(no_lines(&diff("a", vec![l('+', 0, 1)])), None);
        assert_eq!(no_lines(&EditDiff { more: 2, ..EditDiff::default() }), None);
    }

    #[test]
    fn an_edit_with_its_diff_is_in_its_steps_line_with_a_chip_of_its_file() {
        use crate::agent::calls::{Group, chip_words, chips, groups};
        let read = || Tool { name: "read_file".into(), done: true, ok: true, ..Tool::default() };
        let tools = vec![read(), read(), edit(diff("src/a.rs", vec![l('+', 0, 1)]), true), read()];
        assert_eq!(groups(&tools, false, false), vec![Group::Line]);
        let line: Vec<&Tool> = tools.iter().collect();
        assert_eq!(chips(&line).iter().map(chip_words).collect::<Vec<_>>(), ["a.rs +1 \u{2212}0"]);
    }

    #[test]
    fn a_turns_files_are_under_its_last_answer_from_its_request_to_the_next() {
        use Mark::{Answer as A, Other as O, Request as R};
        let marks = [R, A, O, A, R, A, A];
        assert_eq!(turn_span(&marks, 1), None);
        assert_eq!(turn_span(&marks, 3), Some(1..4));
        assert_eq!(turn_span(&marks, 5), None);
        assert_eq!(turn_span(&marks, 6), Some(5..7));
        assert_eq!(turn_span(&marks, 2), None);
        assert_eq!(turn_span(&[A], 0), Some(0..1));
    }

    #[test]
    fn the_files_a_turn_changed_are_built_under_its_last_answer_once_it_is_over() {
        let ui = Ui::new();
        let item = |id: u64, kind: Kind| Item { id, kind };
        let l = vec![
            item(1, Kind::User(crate::model::Question::of("go"))),
            item(2, Kind::assistant(ui.scope)),
            item(3, Kind::Notice("Retrying.".into())),
            item(4, Kind::assistant(ui.scope)),
            item(5, Kind::User(crate::model::Question::of("more"))),
            item(6, Kind::assistant(ui.scope)),
        ];
        assert!(!last_answer(&l, 2, false) && last_answer(&l, 4, false) && last_answer(&l, 6, false));
        // While a turn runs, its last answer builds none yet; an earlier turn's keeps its own.
        assert!(last_answer(&l, 4, true) && !last_answer(&l, 6, true));
        assert!(!last_answer(&l, 3, false) && !last_answer(&l, 1, false) && !last_answer(&l, 999, false));
        // A message read while it worked is within the turn: its files are under the step after it, not before.
        let mut read = crate::model::Question::of("and the tests");
        read.taken_in = true;
        let l = vec![
            item(1, Kind::User(crate::model::Question::of("go"))),
            item(2, Kind::assistant(ui.scope)),
            item(3, Kind::User(read)),
            item(4, Kind::assistant(ui.scope)),
        ];
        assert!(!last_answer(&l, 2, false) && last_answer(&l, 4, false));
        assert!(!last_answer(&l, 2, true), "the turn runs on after the message it read");
        // A note of Code Arena's that is a turn's request (a loop's report) begins a turn: the turn before keeps its
        // own files.
        let mut report = crate::model::Question::of("(Code Arena: loop 2's run 1 (tests) reports:\nall pass)");
        report.note = true;
        let l = vec![
            item(1, Kind::User(crate::model::Question::of("go"))),
            item(2, Kind::assistant(ui.scope)),
            item(3, Kind::User(report)),
            item(4, Kind::assistant(ui.scope)),
        ];
        assert!(last_answer(&l, 2, false) && last_answer(&l, 4, false));
    }

    #[test]
    fn only_an_answers_one_edit_that_went_well_shows_its_diff_alone() {
        let d = diff("a", vec![l('+', 0, 1)]);
        assert!(lone(&[edit(d.clone(), true)]));
        assert!(!lone(&[edit(d.clone(), false)]));
        assert!(!lone(&[edit(d.clone(), true), edit(d, true)]));
        assert!(!lone(&[Tool { done: true, ok: true, ..Tool::default() }]));
    }
}
