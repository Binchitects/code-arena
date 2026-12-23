//! The Metrics view, beside the Terminal in the panel, and the status bar's live line.
//!
//! The view is what the session works out and says (`metrics`, see `ide_metrics.rs` in the program): the turns'
//! timeline (the model, the calls, the wait for the person), the speed of each turn, the cost of each session and
//! the slowest tools. It is asked for when the view is shown and when a turn ends while it is shown, and drawn from
//! what came back: nothing is worked out while a turn streams. The live line is what the session says while a turn
//! writes (`live`): the tokens so far, counted from the words and so "about", and the speed now. Both stay on this
//! machine: the numbers are in the session store, and the window asks the program it is connected to.

use floem::AnyView;
use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::text::Weight;
use floem::views::{Decorators, container, dyn_container, empty, h_stack, label, scroll, v_stack, v_stack_from_iter};
use serde_json::{Value, json};

use crate::agent::answer::{cost, duration, short_time, speed_words, tokens};
use crate::commands;
use crate::ext::State;
use crate::icons::icon;
use crate::layout::View as Pane;
use crate::state::{Send, Ui};
use crate::statusbar::{self, Side};
use crate::widgets::tip::tooltip;
use crate::widgets::{Theme, action};

/// Whether the view is in the window.
pub const READY: bool = true;

/// The key this window asks with: the replies with it are its own (a page's or an editor's are not).
const KEY: &str = "ide";

/// Whose turns are counted: the words the session takes, and what the view's tabs say.
const SCOPES: [(&str, &str); 3] = [("session", "This session"), ("project", "This project"), ("all", "All time")];

/// What the view keeps.
#[derive(Clone, Copy)]
struct Metrics {
    /// The session's last reply, ready to draw.
    data: RwSignal<Option<Value>>,
    scope: RwSignal<&'static str>,
    error: RwSignal<Option<String>>,
    /// The tokens written so far in the running turn and the speed now (none: nothing written, or no turn runs).
    live: RwSignal<Option<(u64, Option<f64>)>>,
    /// How many times the view is built now: a turn that ends asks again only while it is shown.
    views: RwSignal<u32>,
}

impl State for Metrics {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Metrics {
            data: s.create_rw_signal(None),
            scope: s.create_rw_signal("session"),
            error: s.create_rw_signal(None),
            live: s.create_rw_signal(None),
            views: s.create_rw_signal(0),
        }
    }
}

/// What the window asks for.
pub fn request(scope: &str) -> Value {
    json!({"type": "metrics", "key": format!("{KEY}:{scope}"), "scope": scope})
}

fn ask(ui: Ui, send: &Send) {
    let st = ui.state::<Metrics>();
    send(request(st.scope.get_untracked()));
}

/// The live line: "~1.2K tokens · ~38 tok/s" (the tokens are counted from the words, so "about"; the speed only
/// while it writes). Empty when nothing is written.
pub fn live_line(tokens_so_far: u64, tok_s: Option<f64>) -> String {
    if tokens_so_far == 0 {
        return String::new();
    }
    let mut line = format!("~{} tokens", tokens(tokens_so_far));
    if let Some(r) = tok_s.filter(|r| *r > 0.0) {
        line.push_str(&format!(" \u{b7} ~{}", speed_words(r)));
    }
    line
}

/// A cost, or that it is not known (never nothing, never $0).
pub fn money(v: &Value) -> String {
    match v["cost"].as_f64() {
        Some(c) => cost(c, v["currency"].as_str().unwrap_or("$"), v["cost_approx"] == true),
        None => "not known".into(),
    }
}

fn n(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}

/// The totals as a line: "2 turns · 17 s · 41 tok/s (median 38, p95 52) · first token 0.8 s · 8.6K in · 1.2K out".
pub fn totals_line(t: &Value) -> String {
    let turns = n(t, "turns");
    let mut parts = vec![format!("{turns} {}", if turns == 1 { "turn" } else { "turns" })];
    if n(t, "ms") > 0 {
        parts.push(duration(n(t, "ms")));
    }
    if let Some(r) = t["tok_s"].as_f64().filter(|r| *r > 0.0) {
        let spread = match (t["tok_s_median"].as_f64(), t["tok_s_p95"].as_f64()) {
            (Some(m), Some(p)) if m > 0.0 && p > 0.0 => format!(" (median {}, p95 {})", m.round(), p.round()),
            _ => String::new(),
        };
        parts.push(format!("{}{spread}", speed_words(r)));
    }
    if let Some(f) = t["first_token_ms"].as_u64() {
        parts.push(format!("first token {}", short_time(f)));
    }
    parts.push(format!("{} in \u{b7} {} out", tokens(n(t, "prompt")), tokens(n(t, "completion"))));
    parts.join(" \u{b7} ")
}

/// A turn's bar: its width as a share of the longest turn's (at least 2, so a short one is seen), then the shares of
/// the model, the calls and the wait in it, which add up to 100 whatever the parts say.
pub fn bar_of(turn: &Value, longest: u64) -> [f64; 4] {
    let ms = n(turn, "ms");
    if ms == 0 || longest == 0 {
        return [0.0; 4];
    }
    let share = |v: u64| (100.0 * v as f64 / ms as f64).clamp(0.0, 100.0);
    let tools = share(n(turn, "tools_ms"));
    let wait = share(n(turn, "wait_ms")).min(100.0 - tools);
    [(100.0 * ms as f64 / longest as f64).clamp(2.0, 100.0), 100.0 - tools - wait, tools, wait]
}

/// The speeds of the turns as heights of bars, 0 to `top` (none for a turn with no speed: a gap, not a zero).
pub fn spark_heights(values: &[Option<f64>], top: f64) -> Vec<Option<f64>> {
    let max = values.iter().flatten().fold(0.0_f64, |a, v| a.max(*v));
    values.iter().map(|v| v.filter(|v| *v > 0.0 && max > 0.0).map(|v| (top * v / max).max(1.0))).collect()
}

/// A line of small grey words, wrapped.
fn note(t: Theme, text: impl Fn() -> String + 'static) -> impl IntoView {
    label(text).style(move |s| s.font_size(12.0).line_height(1.4).color(t.get().desc).text_overflow(TextOverflow::Wrap))
}

fn heading(text: &'static str) -> impl IntoView {
    label(move || text).style(|s| s.font_size(11.0).font_weight(Weight::BOLD).margin_top(8.0).selectable(false))
}

/// One row of a list: a number at the left, the name, and what is grey after it.
fn row(t: Theme, left: String, name: String, grey: String) -> AnyView {
    h_stack((
        label(move || left.clone()).style(|s| s.min_width(72.0).justify_end()),
        label(move || name.clone()).style(|s| s.min_width(0.0).text_ellipsis()),
        label(move || grey.clone()).style(move |s| s.flex_shrink(0.0_f32).color(t.get().desc)),
    ))
    .style(|s| s.items_center().gap(10.0).height(crate::widgets::look::ROW).width_full())
    .into_any()
}

/// The tabs: one button for each scope.
fn tabs(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let st = ui.state::<Metrics>();
    h_stack_from(SCOPES.iter().map(|(id, name)| {
        let (id, name) = (*id, *name);
        let send = send.clone();
        label(move || name)
            .on_click_stop(move |_| {
                if st.scope.get_untracked() != id {
                    st.scope.set(id);
                    st.data.set(None);
                    ask(ui, &send);
                }
            })
            .style(move |s| {
                let c = t.get();
                s.padding_horiz(8.0)
                    .padding_vert(3.0)
                    .border_radius(crate::widgets::look::R_SM)
                    .cursor(CursorStyle::Pointer)
                    .apply_if(st.scope.get() == id, |s| s.background(c.list_hover))
            })
            .into_any()
    }))
}

fn h_stack_from(items: impl Iterator<Item = AnyView>) -> AnyView {
    floem::views::h_stack_from_iter(items).style(|s| s.gap(4.0).items_center()).into_any()
}

/// The view's content for the numbers as they are.
fn content(ui: Ui, send: Send, data: Option<Value>, error: Option<String>) -> AnyView {
    let t = ui.colors;
    let mut rows: Vec<AnyView> = vec![tabs(ui, send)];
    if let Some(e) = error {
        rows.push(note(t, move || e.clone()).style(move |s| s.color(t.get().warning)).into_any());
    }
    let Some(d) = data else {
        rows.push(note(t, || "Counting\u{2026}".into()).into_any());
        return v_stack_from_iter(rows).style(|s| s.gap(8.0).padding(12.0).width_full()).into_any();
    };
    if n(&d["total"], "turns") == 0 {
        rows.push(note(t, || "No turns kept in that time.".into()).into_any());
        return v_stack_from_iter(rows).style(|s| s.gap(8.0).padding(12.0).width_full()).into_any();
    }
    let line = totals_line(&d["total"]);
    rows.push(label(move || line.clone()).style(|s| s.line_height(1.4).text_overflow(TextOverflow::Wrap)).into_any());
    let c = t.get_untracked();
    let turns = d["turns"].as_array().cloned().unwrap_or_default();
    rows.push(heading("TIME IN EACH TURN: THE MODEL, THE CALLS, WAITING FOR YOU").into_any());
    let longest = turns.iter().map(|x| n(x, "ms")).max().unwrap_or(0);
    let bars: Vec<AnyView> = turns
        .iter()
        .map(|turn| {
            let [whole, model, tools, wait] = bar_of(turn, longest);
            let tip = format!(
                "{}: the model {}, the calls {}, waiting {}",
                duration(n(turn, "ms")),
                short_time(n(turn, "model_ms")),
                short_time(n(turn, "tools_ms")),
                short_time(n(turn, "wait_ms"))
            );
            let part = move |pct: f64, color| empty().style(move |s| s.width_pct(pct).height_full().background(color));
            let bar = h_stack((part(model, c.charts_blue), part(tools, c.charts_green), part(wait, c.charts_yellow)))
                .style(move |s| s.width_pct(whole).height(8.0).border_radius(2.0).background(c.charts_lines));
            tooltip(container(bar).style(|s| s.width_full().height(10.0).items_center()), move || {
                let tip = tip.clone();
                label(move || tip.clone())
            })
            .style(|s| s.width_full())
            .into_any()
        })
        .collect();
    rows.push(v_stack_from_iter(bars).style(|s| s.width_full().gap(2.0)).into_any());
    let speeds: Vec<Option<f64>> = turns.iter().map(|x| x["tok_s"].as_f64()).collect();
    let top = speeds.iter().flatten().fold(0.0_f64, |a, v| a.max(*v));
    if top > 0.0 {
        let line = format!("SPEED BY TURN (TOP {})", speed_words(top).to_uppercase());
        rows.push(
            label(move || line.clone())
                .style(|s| s.font_size(11.0).font_weight(Weight::BOLD).margin_top(8.0))
                .into_any(),
        );
        let columns: Vec<AnyView> = spark_heights(&speeds, 32.0)
            .into_iter()
            .map(|h| {
                container(empty().style(move |s| match h {
                    Some(h) => s.width(4.0).height(h).background(c.charts_blue),
                    None => s.width(4.0).height(1.0).background(c.charts_lines),
                }))
                .style(|s| s.height(32.0).items_end())
                .into_any()
            })
            .collect();
        rows.push(floem::views::h_stack_from_iter(columns).style(|s| s.gap(2.0).items_end().height(32.0)).into_any());
    }
    let sessions = d["sessions"].as_array().cloned().unwrap_or_default();
    let title = if d["cost_known"] == true { "COST BY SESSION" } else { "COST BY SESSION (NO MODEL'S PRICE IS KNOWN)" };
    rows.push(label(move || title).style(|s| s.font_size(11.0).font_weight(Weight::BOLD).margin_top(8.0)).into_any());
    for s in sessions {
        let turns = n(&s, "turns");
        let grey = format!(
            "{turns} {} \u{b7} {} \u{b7} {} tokens",
            if turns == 1 { "turn" } else { "turns" },
            duration(n(&s, "ms")),
            tokens(n(&s, "prompt") + n(&s, "completion"))
        );
        rows.push(row(t, money(&s), s["day"].as_str().unwrap_or("").to_string(), grey));
    }
    let tools = d["tools"].as_array().cloned().unwrap_or_default();
    if !tools.is_empty() {
        rows.push(heading("SLOWEST TOOLS").into_any());
        for tool in tools {
            let calls = n(&tool, "calls");
            let grey = format!("{calls} {}", if calls == 1 { "call" } else { "calls" });
            rows.push(row(t, duration(n(&tool, "ms")), tool["tool"].as_str().unwrap_or("").to_string(), grey));
        }
    }
    v_stack_from_iter(rows).style(|s| s.gap(4.0).padding(12.0).width_full().font_size(13.0)).into_any()
}

/// The view's own content: asked for as it is built, drawn again only when an answer comes.
pub fn view(ui: Ui, send: Send) -> AnyView {
    let st = ui.state::<Metrics>();
    st.views.update(|v| *v += 1);
    ask(ui, &send);
    let what = create_memo(move |_| (st.data.get(), st.error.get(), st.scope.get()));
    let body = dyn_container(move || what.get(), move |(data, error, _)| content(ui, send.clone(), data, error))
        .style(|s| s.width_full());
    scroll(v_stack((body,)))
        .on_cleanup(move || st.views.update(|v| *v = v.saturating_sub(1)))
        .style(|s| s.size_full())
        .into_any()
}

/// The actions in its title: read the numbers again.
pub fn actions(ui: Ui, send: Send) -> Option<AnyView> {
    let t = ui.colors;
    Some(tooltip(action(t, "refresh", move || ask(ui, &send)), || label(|| "Refresh")).into_any())
}

/// The status bar's live line: shown only while a turn has written something, and it opens the view.
fn live_item(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let st = ui.state::<Metrics>();
    let line =
        create_memo(move |_| st.live.with(|l| l.map(|(tokens, speed)| live_line(tokens, speed)).unwrap_or_default()));
    let inner = h_stack((icon("graph", statusbar::ICON), label(move || line.get())))
        .on_click_stop(move |_| {
            commands::run(ui, &send, Pane::Metrics.command());
        })
        .style(move |s| {
            statusbar::item(t, s)
                .cursor(CursorStyle::Pointer)
                .gap(4.0)
                .apply_if(line.with(String::is_empty), |s| s.hide())
        });
    tooltip(inner, || {
        label(|| "What the turn has written so far, counted from the words (so about), and how fast it writes now")
    })
    .style(|s| s.height_full())
    .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    statusbar::add("status.live", Side::Right, 286, live_item);
}

/// The session's messages that are this part's: the numbers asked for, and the live line. Never taken away.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = ui.state::<Metrics>();
    let clear = || {
        if st.live.get_untracked().is_some() {
            st.live.set(None);
        }
    };
    match m["type"].as_str().unwrap_or("") {
        "metrics" => {
            // Another face's reply, or one for a scope left, is not this window's.
            if m["key"].as_str() != Some(&format!("{KEY}:{}", st.scope.get_untracked())) {
                return false;
            }
            match m["error"].as_str() {
                Some(e) => st.error.set(Some(e.to_string())),
                None => {
                    st.error.set(None);
                    st.data.set(Some(m.clone()));
                }
            }
        }
        "live" => st.live.set(Some((m["tokens"].as_u64().unwrap_or(0), m["tok_s"].as_f64()))),
        "turn_start" => clear(),
        "turn_end" => {
            clear();
            // Only the session's own numbers: the project's and all time's are a scan of the store, asked for by hand.
            if st.views.get_untracked() > 0 && st.scope.get_untracked() == "session" {
                ask(ui, send);
            }
        }
        "state" if m["running"] != true => clear(),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn the_live_line_says_the_tokens_about_and_the_speed_only_while_it_writes() {
        assert_eq!(live_line(0, Some(40.0)), "");
        assert_eq!(live_line(1234, Some(38.4)), "~1.2K tokens \u{b7} ~38 tok/s");
        assert_eq!(live_line(50, None), "~50 tokens");
        assert_eq!(live_line(50, Some(0.0)), "~50 tokens");
        assert_eq!(live_line(50, Some(3.46)), "~50 tokens \u{b7} ~3.5 tok/s");
    }

    #[test]
    fn a_cost_not_known_is_said_so_and_never_nothing() {
        assert_eq!(money(&json!({"cost": null})), "not known");
        assert_eq!(money(&json!({"cost": 0.0123})), "$0.012");
        assert_eq!(money(&json!({"cost": 12.5, "currency": "EUR", "cost_approx": false})), "12.50 EUR");
    }

    #[test]
    fn the_totals_read_as_one_line_and_leave_out_what_was_not_measured() {
        let t = json!({"turns": 2, "ms": 17_000, "tok_s": 41.0, "tok_s_median": 38.0, "tok_s_p95": 52.0,
                       "first_token_ms": 800, "prompt": 8600, "completion": 1200});
        assert_eq!(
            totals_line(&t),
            "2 turns \u{b7} 17 s \u{b7} 41 tok/s (median 38, p95 52) \u{b7} first token 0.8 s \u{b7} 8.6K in \u{b7} 1.2K out"
        );
        assert_eq!(totals_line(&json!({"turns": 1, "prompt": 5, "completion": 2})), "1 turn \u{b7} 5 in \u{b7} 2 out");
    }

    #[test]
    fn a_turns_bar_has_parts_that_add_up_whatever_the_parts_say() {
        let turn = json!({"ms": 10_000, "tools_ms": 4000, "wait_ms": 1000});
        assert_eq!(bar_of(&turn, 20_000), [50.0, 50.0, 40.0, 10.0]);
        let odd = bar_of(&json!({"ms": 1000, "tools_ms": 5000, "wait_ms": 5000}), 1000);
        assert!((odd[1] + odd[2] + odd[3] - 100.0).abs() < 1e-9, "{odd:?}");
        assert_eq!(bar_of(&json!({"ms": 0}), 0), [0.0; 4]);
        assert_eq!(bar_of(&json!({"ms": 1}), 1_000_000)[0], 2.0, "a short turn is still seen");
    }

    #[test]
    fn the_speeds_are_heights_with_a_gap_for_a_turn_with_none() {
        assert_eq!(spark_heights(&[Some(10.0), None, Some(40.0)], 32.0), [Some(8.0), None, Some(32.0)]);
        assert_eq!(spark_heights(&[None, Some(0.0)], 32.0), [None, None]);
        assert_eq!(spark_heights(&[Some(0.1), Some(1000.0)], 32.0)[0], Some(1.0), "never under a pixel");
        assert!(spark_heights(&[], 32.0).is_empty());
    }

    fn sent() -> (Send, Rc<RefCell<Vec<Value>>>) {
        let said = Rc::new(RefCell::new(Vec::new()));
        let log = said.clone();
        (Rc::new(move |v| log.borrow_mut().push(v)), said)
    }

    #[test]
    fn the_window_takes_its_own_reply_and_the_live_line_and_a_turns_end_clears_it() {
        let ui = Ui::new();
        let (send, said) = sent();
        let st = ui.state::<Metrics>();
        // Another face's reply is not this window's.
        take(ui, &json!({"type": "metrics", "key": "web:session", "total": {"turns": 1}}), &send);
        assert!(st.data.get_untracked().is_none());
        take(ui, &json!({"type": "metrics", "key": "ide:session", "total": {"turns": 1}}), &send);
        assert!(st.data.get_untracked().is_some());
        take(ui, &json!({"type": "metrics", "key": "ide:session", "error": "busy"}), &send);
        assert_eq!(st.error.get_untracked().as_deref(), Some("busy"));
        // The live line.
        take(ui, &json!({"type": "live", "tokens": 1200, "tok_s": 38.0}), &send);
        assert_eq!(st.live.get_untracked(), Some((1200, Some(38.0))));
        take(ui, &json!({"type": "state", "running": true}), &send);
        assert!(st.live.get_untracked().is_some());
        // A turn that ends asks again only while the view is shown.
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!((st.live.get_untracked(), said.borrow().len()), (None, 0));
        st.views.set(1);
        take(ui, &json!({"type": "live", "tokens": 5}), &send);
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(said.borrow().as_slice(), [request("session")]);
        // The project's and all time's numbers are a scan: not asked again at every turn's end.
        st.scope.set("project");
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(said.borrow().len(), 1);
        st.scope.set("session");
        take(ui, &json!({"type": "live", "tokens": 5}), &send);
        take(ui, &json!({"type": "turn_start"}), &send);
        assert_eq!(st.live.get_untracked(), None);
    }

    #[test]
    fn the_view_is_in_the_window_with_a_command_of_its_own() {
        assert!(Pane::Metrics.written());
        assert_eq!(Pane::Metrics.command(), "codeArena.view.metrics");
        assert_eq!(request("project"), json!({"type": "metrics", "key": "ide:project", "scope": "project"}));
    }
}
