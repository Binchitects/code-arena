//! The checklist's bar over the input, beside the plan's: the checklist on in the session's chat, how many of its
//! items are ticked (with a bar of the same); a click opens it to the items, each with its mark. Read from the
//! driver's `tasks{checklist}` (what the session last heard from Arena), so it asks Arena nothing; the boxes to tick
//! are the Plan view's (`checklists.rs`).

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, label, v_stack};
use serde_json::{Value, json};

use crate::checklists::{Item, On, listing_of};
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::bold;

/// The checklist as the bar shows it, and whether it is open to the items.
#[derive(Clone, Copy)]
struct Bar {
    on: RwSignal<Option<On>>,
    open: RwSignal<bool>,
}

impl crate::ext::State for Bar {
    fn new(ui: Ui) -> Self {
        Bar { on: ui.scope.create_rw_signal(None), open: ui.scope.create_rw_signal(false) }
    }
}

/// The checklist in a `tasks` message (none: none is on).
pub fn on_of(m: &Value) -> Option<On> {
    if !m["checklist"].is_object() {
        return None;
    }
    listing_of(&json!({"on": m["checklist"]})).on
}

/// What the bar's line says after the name: " · 1 of 3 ticked".
pub fn said(on: &On) -> String {
    format!(" · {} of {} ticked", on.done, on.total)
}

fn view(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let Bar { on, open } = ui.state::<Bar>();
    let words = move |f: fn(&On) -> String| move || on.with(|c| c.as_ref().map(f).unwrap_or_default());
    let chevron =
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0).into_any());
    let line = h_stack((
        chevron,
        label(|| "Checklist").style(move |s| bold(s).font_size(12.0)),
        label(words(|c| c.name.clone()))
            .style(|s| s.font_size(12.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
        label(words(said)).style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
    ))
    .style(|s| s.gap(5.0).items_center().width_full().cursor(CursorStyle::Pointer))
    .on_click_stop(move |_| open.update(|o| *o = !*o));
    let fill = empty().style(move |s| {
        let pct = on.with(|c| c.as_ref().map_or(0.0, |c| 100.0 * c.done as f64 / c.total.max(1) as f64));
        s.height_full().width_pct(pct).background(t.get().progress)
    });
    let track = h_stack((fill,)).style(move |s| {
        let c = t.get();
        s.height(2.0).width_full().margin_top(4.0).background(crate::widgets::mix(c.widget, c.fg, 0.15))
    });
    let shown = create_memo(move |_| open.get());
    let items = dyn_container(
        move || shown.get(),
        move |o| {
            if !o {
                return empty().into_any();
            }
            dyn_stack(
                move || on.with(|c| c.as_ref().map(|c| c.items.clone()).unwrap_or_default()),
                |i: &Item| format!("{}|{}|{}", i.number, i.done, i.text),
                move |i| item(ui, i),
            )
            .style(|s| s.flex_col().gap(2.0).margin_top(6.0).width_full())
            .into_any()
        },
    );
    v_stack((line, track, items)).style(move |s| super::bar(t, s).apply_if(on.with(Option::is_none), |s| s.hide()))
}

/// An item under the bar: its mark and its words.
fn item(ui: Ui, i: Item) -> impl IntoView {
    let t = ui.colors;
    let status = if i.done { "done" } else { "todo" };
    let words = format!("{}. {}", i.number, crate::bidi::isolate(&i.text));
    h_stack((
        icon(crate::plan_view::mark(status, &t.get_untracked()).0, 14.0)
            .style(move |st| st.color(crate::plan_view::mark(status, &t.get()).1)),
        label(move || words.clone()).style(|s| s.font_size(12.0).min_width(0.0).text_overflow(TextOverflow::Wrap)),
    ))
    .style(|s| s.gap(6.0).items_center().padding_left(19.0))
}

/// What it adds to the window's registries, once at start: its bar over the input, under the plan's.
pub fn register(_ui: Ui, _send: &Send) {
    super::slots::add(super::slots::Slot::Bars, "checklist", 12, |ui, _| view(ui).into_any());
}

/// The session's message of its tasks, the checklist's part taken in. Never taken away (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] == "tasks" {
        let now = on_of(m);
        let on = ui.state::<Bar>().on;
        // Set only when it changed: the bar draws again on every set.
        if on.with_untracked(|c| *c != now) {
            on.set(now);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checklist_is_read_from_tasks_and_says_how_far_it_is() {
        let m = json!({"type": "tasks", "checklist": {"name": "Before a merge", "done": 1, "total": 2,
            "items": [{"number": 1, "text": "tests", "done": true}, {"number": 2, "text": "docs", "done": false}]}});
        let on = on_of(&m).expect("on");
        assert_eq!((on.name.as_str(), on.items.len(), on.items[0].done), ("Before a merge", 2, true));
        assert_eq!(said(&on), " · 1 of 2 ticked");
        assert_eq!(on_of(&json!({"type": "tasks", "plan": null})), None);
    }
}
