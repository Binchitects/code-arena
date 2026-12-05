//! The session's messages about the thread as a whole: that a turn began, and the thread the session kept, made
//! into items. What is one part's is taken in by that part (a request's by `question`, an answer's words and its
//! turn's end by `answer`, a call's by `tools`, a notice by `thread`, the agent's question by `ask`, a queued
//! message by `queue`, the bars' by each bar): see `ext.rs` for the order.
//!
//! Also what the chat's own commands and the turns' ends ask of the window: `ui_action{open, text?}` opens a view
//! (`/tasks`, `/context`, `/projects`, `/loop`, `/goal TEXT`, `/resume`); `status_line{text}` (and `status_line`
//! in `state`) is the person's `statusLine` command's line, an item of the status bar; a `notice` with `toast` is
//! what the session's background work said meanwhile, a toast as well as its line in the thread.

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::views::{Decorators, label};
use serde_json::Value;

use crate::layout::View;
use crate::model::Item;
use crate::state::{Send, Ui};
use crate::statusbar;

/// The status line's text; empty: the item is hidden.
#[derive(Clone, Copy)]
struct Line {
    text: RwSignal<String>,
}

impl crate::ext::State for Line {
    fn new(ui: Ui) -> Line {
        Line { text: ui.scope.create_rw_signal(String::new()) }
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    // Between the chord's message (160) and the window's (170): the person's own line, as VS Code puts an
    // extension's item on the left.
    statusbar::add("status.statusLine", statusbar::Side::Left, 165, |ui, _send| {
        let t = ui.colors;
        let text = ui.state::<Line>().text;
        label(move || text.get())
            .style(move |s| statusbar::item(t, s).apply_if(text.with(String::is_empty), |s| s.hide()))
            .into_any()
    });
}

/// The session's message that a turn began, taken in, and what the commands ask of the window. Never taken away
/// from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "turn_start" => ui.running.set(true),
        "ui_action" => open(ui, send, m["open"].as_str().unwrap_or(""), m["text"].as_str().unwrap_or("")),
        "status_line" => line(ui, m["text"].as_str().unwrap_or("")),
        "state" => {
            if let Some(t) = m["status_line"].as_str() {
                line(ui, t);
            }
        }
        // Not again for a turn said again to a face that came late.
        "notice" if m["toast"] == true && m["replay"] != true => {
            let text = m["text"].as_str().unwrap_or("");
            if m["problem"] == true {
                crate::widgets::toast::warning(ui, text);
            } else {
                crate::widgets::toast::info(ui, text);
            }
        }
        _ => {}
    }
    false
}

/// The status line's text, set only when it is another.
fn line(ui: Ui, text: &str) {
    let l = ui.state::<Line>();
    if l.text.with_untracked(|t| t != text) {
        l.text.set(text.to_string());
    }
}

/// Which view a command opens, by the name `ui_action` gives it.
#[derive(Debug, PartialEq)]
enum Opens {
    View(View),
    Command(&'static str),
    Goal,
}

fn opens(name: &str) -> Option<Opens> {
    Some(match name {
        "tasks" => Opens::View(View::Tasks),
        "projects" => Opens::View(View::Projects),
        "sessions" => Opens::View(View::Sessions),
        "context" => Opens::Command("codeArena.agent.showContext"),
        "loops" => Opens::Command(crate::loops::LOOPS),
        "goal" => Opens::Goal,
        _ => return None,
    })
}

/// `ui_action{open, text}`: the view opened, the goal's form with the text typed after `/goal`.
fn open(ui: Ui, send: &Send, name: &str, text: &str) {
    match opens(name) {
        Some(Opens::View(v)) => ui.reveal(v),
        Some(Opens::Command(id)) => {
            crate::commands::run(ui, send, id);
        }
        Some(Opens::Goal) => super::goal_form::open(ui, text, false),
        None => {}
    }
}

/// The items the thread was last made of (`thread_of`), those of each message by what it was made from: a state that
/// says them again (another face's sync, an account changed, the window behind) finds them by it.
/// Those of the session they were made for only: another session's are never found again in this one's.
#[derive(Clone, Copy)]
struct Made {
    items: RwSignal<Vec<(u64, Vec<Item>)>>,
    session: RwSignal<String>,
}

impl crate::ext::State for Made {
    fn new(ui: Ui) -> Made {
        Made { items: ui.scope.create_rw_signal(Vec::new()), session: ui.scope.create_rw_signal(String::new()) }
    }
}

/// What an item is made from, in short: the message it was read from (a step, from its answer and the calls kept
/// with it), and whether the turn runs when that changes it (a call that has not ended is shown so).
fn made_of(msg: &Value, running: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.to_string().hash(&mut h);
    let open = msg["tool_calls"].as_array().is_some_and(|c| c.iter().any(|c| c["done"] != true));
    (open && running).hash(&mut h);
    h.finish()
}

/// The thread the session kept, as items. The items made from the same message as those the thread was last made of
/// are those items: their ids and their signals, so their views are kept as they are drawn (laid out, scrolled to,
/// selected, opened) rather than made again; and they are found before any is made, so no item is made for nothing.
pub fn thread_of(ui: Ui, m: &Value) -> Vec<Item> {
    let made = ui.state::<Made>();
    let session = m["session"].as_str().unwrap_or("");
    let mut had: std::collections::HashMap<u64, std::collections::VecDeque<Vec<Item>>> = Default::default();
    if made.session.with_untracked(|s| s == session) {
        made.items.update(|l| {
            for (print, items) in l.drain(..) {
                had.entry(print).or_default().push_back(items);
            }
        });
    } else {
        made.session.set(session.to_string());
    }
    let all = made_into(ui, m, |print| had.get_mut(&print).and_then(std::collections::VecDeque::pop_front));
    let items: Vec<Item> = all.iter().flat_map(|(_, items)| items.iter().cloned()).collect();
    made.items.set(all);
    // Which steps' calls join the line before them, worked out again: an item found again may have joined another.
    super::tools::join_all(&items);
    items
}

/// An earlier page of the thread (`older`), as items: put before those it was last made of, to be found again too.
/// Its lines are worked out once it is put before the thread (`tools::join_all` over the whole).
pub fn older_of(ui: Ui, m: &Value) -> Vec<Item> {
    let mut all = made_into(ui, m, |_| None);
    let items: Vec<Item> = all.iter().flat_map(|(_, items)| items.iter().cloned()).collect();
    ui.state::<Made>().items.update(|l| {
        all.append(l);
        *l = all;
    });
    items
}

/// The messages kept, each as the items made of it with what it was made from: those `again` finds by it, else
/// made now.
fn made_into(ui: Ui, m: &Value, mut again: impl FnMut(u64) -> Option<Vec<Item>>) -> Vec<(u64, Vec<Item>)> {
    let running = m["running"] == true;
    let mut all = Vec::new();
    for msg in m["messages"].as_array().into_iter().flatten() {
        let print = made_of(msg, running);
        let items = again(print).unwrap_or_else(|| items_of(ui, msg, running));
        if !items.is_empty() {
            all.push((print, items));
        }
    }
    all
}

/// The items one message the session kept is made into.
fn items_of(ui: Ui, msg: &Value, running: bool) -> Vec<Item> {
    let mut items = Vec::new();
    match msg["role"].as_str() {
        Some("user") => items.extend(super::question::kept(ui, msg)),
        // Each step of an answer an item of its own, as it was when it streamed.
        Some("assistant") => items.push(super::answer::kept(ui, msg, running)),
        Some("mark") if msg["type"] == "compaction" => items.push(super::compaction::kept(ui, msg)),
        _ => {}
    }
    // A turn's last message says how it ended, as the turn's end said it when it came; its time with it when the model
    // said nothing in it (the session keeps it on the request then).
    let alone = msg["usage"]["ms"].as_u64().filter(|_| msg["role"] != "assistant");
    if let Some(kind) = super::answer::end_line(msg["ended"].as_str().unwrap_or(""), msg["error"].as_str(), alone) {
        items.push(Item { id: ui.id(), kind });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    #[test]
    fn a_compaction_mark_is_an_item_where_it_is() {
        let ui = crate::state::Ui::new();
        let m = serde_json::json!({"messages": [
            {"role": "user", "text": "one", "q": 1, "covered": true},
            {"role": "mark", "type": "compaction", "after_q": 1, "summary": "So far: one."},
            {"role": "user", "text": "two", "q": 2}]});
        let items = thread_of(ui, &m);
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[1].kind, Kind::Compaction { after_q: 1, summary, .. } if summary == "So far: one."));
    }

    #[test]
    fn a_thread_read_back_says_how_each_turn_ended_after_its_last_message() {
        let ui = crate::state::Ui::new();
        let m = serde_json::json!({"messages": [
            {"role": "user", "text": "one", "q": 1},
            {"role": "assistant", "text": "Half an ans", "turn": 1, "ended": "stopped"},
            {"role": "user", "text": "two", "q": 2},
            {"role": "tool", "text": "This call did not end", "turn": 2, "ended": "interrupted"},
            {"role": "user", "text": "three", "q": 3, "ended": "failed", "error": "the gateway said 400",
             "usage": {"ms": 2000}},
            {"role": "user", "text": "four", "q": 4},
            {"role": "assistant", "text": "Done.", "turn": 4, "ended": "ok"},
            {"role": "user", "text": "five", "q": 5},
            {"role": "assistant", "text": "Work", "turn": 5, "ended": "running"}]});
        let shown: Vec<String> = thread_of(ui, &m)
            .iter()
            .map(|i| match &i.kind {
                Kind::User(_) => "?".into(),
                Kind::Assistant(_) => "answer".into(),
                Kind::Notice(t) => format!("notice: {t}"),
                Kind::Error(t) => format!("error: {t}"),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            shown,
            [
                "?",
                "answer",
                "notice: Stopped.",
                "?",
                "error: Interrupted: Code Arena closed before the turn ended.",
                "?",
                "error: the gateway said 400 (after 2 s)",
                "?",
                "answer",
                "?",
                "answer"
            ]
        );
    }

    /// The thread said again (synced from another device, an account changed, the window behind) keeps the items it
    /// had where they are made from the same messages: their ids, so their views are not made again, and their
    /// signals, so what was done with them is kept (a summary opened). What changed is made again, and an item of a
    /// message is found again only as the kind it was.
    #[test]
    fn the_thread_said_again_keeps_the_items_made_of_the_same_messages() {
        let ui = crate::state::Ui::new();
        let turn = |q: u64, answer: &str| {
            [
                serde_json::json!({"role": "user", "text": format!("question {q}"), "q": q}),
                serde_json::json!({"role": "assistant", "text": answer, "turn": q, "ended": "stopped"}),
            ]
        };
        let thread =
            |turns: Vec<[Value; 2]>, running: bool| serde_json::json!({"messages": turns.concat(), "running": running});
        let first = thread_of(ui, &thread(vec![turn(1, "One."), turn(2, "Two.")], false));
        assert_eq!(first.len(), 6, "a question, its answer and how it ended, twice");
        let Kind::Assistant(one) = first[1].kind else { panic!("an answer") };
        one.open.set(Some(true));
        // The second answer is longer now, and a third turn came.
        let again = thread_of(ui, &thread(vec![turn(1, "One."), turn(2, "Two, and more."), turn(3, "Three.")], false));
        let ids = |items: &[Item]| items.iter().map(|i| i.id).collect::<Vec<_>>();
        let (was, now) = (ids(&first), ids(&again));
        assert_eq!(now[..4], was[..4], "the first turn, and the second's question");
        assert!(now[4..].iter().all(|id| !was.contains(id)), "the answer that changed (and its end), and the new turn");
        let Kind::Assistant(kept) = again[1].kind else { panic!("an answer") };
        assert!(
            kept.open.get_untracked() == Some(true) && kept.text.get_untracked() == "One.",
            "the same answer, as it was left"
        );
        // Made from the same messages again: all of it kept, and nothing made for it (no id taken, so no signal
        // made); a call not ended reads otherwise while the turn runs.
        let next = ui.id();
        let thrice = thread_of(ui, &thread(vec![turn(1, "One."), turn(2, "Two, and more."), turn(3, "Three.")], false));
        assert_eq!(ids(&thrice), now);
        assert_eq!(ui.id(), next + 1, "no item made");
        let open = |running| {
            let mut t = turn(1, "One.");
            t[1]["tool_calls"] = serde_json::json!([{"id": "c1", "name": "run_shell", "done": false}]);
            thread(vec![t], running)
        };
        let ended = thread_of(ui, &open(false));
        let running = thread_of(ui, &open(true));
        assert_eq!(running[0].id, ended[0].id);
        assert_ne!(running[1].id, ended[1].id, "the call shown running, not ended");
        // Another session's thread of the same messages is its own: nothing of this one's is found in it.
        let mut other = open(true);
        other["session"] = serde_json::json!("another");
        let elsewhere = thread_of(ui, &other);
        assert!(elsewhere.iter().all(|i| running.iter().all(|r| r.id != i.id)));
        // The first message alone: its answer's ending is not taken for the question's.
        let alone = thread_of(ui, &serde_json::json!({"messages": [turn(1, "One.")[1].clone()]}));
        assert!(matches!(alone[0].kind, Kind::Assistant(_)) && matches!(alone[1].kind, Kind::Notice(_)));
    }

    /// A thread in short: each request, each step with its words and its calls, each compaction's mark.
    fn steps_of(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match &i.kind {
                Kind::User(q) => format!("? {}", q.text),
                Kind::Assistant(a) => {
                    let calls: Vec<String> = a.tools.with_untracked(|t| t.iter().map(|t| t.id.clone()).collect());
                    format!("{} {calls:?}", a.text.get_untracked())
                }
                Kind::Compaction { after_q, .. } => format!("compacted after {after_q}"),
                _ => "other".into(),
            })
            .collect()
    }

    #[test]
    fn a_long_turn_read_back_has_the_steps_it_streamed_and_its_compaction_between_the_same_two() {
        use serde_json::json;
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        let step = |s: usize, call: bool| {
            take(json!({"type": "text", "delta": format!("Step {s}.")}));
            take(json!({"type": "step_end"}));
            if call {
                let id = format!("lt-{s}");
                take(json!({"type": "tool_start", "id": id, "name": "run_shell", "subject": "ls"}));
                take(json!({"type": "tool_end", "id": id, "name": "run_shell", "ok": true, "text": "ok"}));
            }
        };
        // As it streams: three steps, then the turn's first two summarized and kept with the session (the last
        // step kept as it was), then two more, the last the answer.
        take(json!({"type": "user", "text": "longturn", "q": 1}));
        take(json!({"type": "turn_start"}));
        (1..=3).for_each(|s| step(s, true));
        take(json!({"type": "steps_compacted", "summary": "So far: steps 1 and 2.", "steps": 1}));
        step(4, true);
        step(5, false);
        take(json!({"type": "turn_end", "ok": true}));
        let live = ui.items.with_untracked(|l| steps_of(l));
        let calls = |s: usize| format!("Step {s}. [\"lt-{s}\"]");
        let want = [
            "? longturn".to_string(),
            calls(1),
            calls(2),
            "compacted after 1".into(),
            calls(3),
            calls(4),
            "Step 5. []".into(),
        ];
        assert_eq!(live, want);
        assert!(super::super::compaction::covers_now(ui, 1), "its question covered, as an earlier one is");
        // Read back as the session keeps it: each answer with its calls, their results, and the mark before the
        // first message after what the compaction covers.
        let answer = |s: usize| {
            json!({"role": "assistant", "text": format!("Step {s}."), "turn": 1, "tools": ["run_shell"],
                   "tool_calls": [{"id": format!("lt-{s}"), "name": "run_shell", "done": true, "ok": true, "text": "ok"}]})
        };
        let result = json!({"role": "tool", "text": "ok", "turn": 1});
        let page = json!({"messages": [
            {"role": "user", "text": "longturn", "q": 1, "covered": true},
            answer(1), result, answer(2), result,
            {"role": "mark", "type": "compaction", "after_q": 1, "summary": "So far: steps 1 and 2."},
            answer(3), result, answer(4), result,
            {"role": "assistant", "text": "Step 5.", "turn": 1, "ended": "ok"},
        ]});
        assert_eq!(steps_of(&thread_of(ui, &page)), want);
        assert_eq!(super::super::compaction::covered_in(&page), 1);
    }

    #[test]
    fn each_view_a_command_opens_is_known_by_its_name() {
        assert_eq!(opens("tasks"), Some(Opens::View(View::Tasks)));
        assert_eq!(opens("sessions"), Some(Opens::View(View::Sessions)));
        assert_eq!(opens("context"), Some(Opens::Command("codeArena.agent.showContext")));
        assert_eq!(opens("loops"), Some(Opens::Command(crate::loops::LOOPS)));
        assert_eq!(opens("goal"), Some(Opens::Goal));
        assert_eq!(opens("nowhere"), None);
    }

    #[test]
    fn the_status_line_is_set_by_its_message_and_by_state_and_a_toast_is_left_to_the_thread_too() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        assert!(!take(ui, &serde_json::json!({"type": "status_line", "text": "main · qwen"}), &send));
        assert_eq!(ui.state::<Line>().text.get_untracked(), "main · qwen");
        take(ui, &serde_json::json!({"type": "state", "messages": []}), &send);
        assert_eq!(ui.state::<Line>().text.get_untracked(), "main · qwen", "a state without one keeps it");
        take(ui, &serde_json::json!({"type": "state", "status_line": ""}), &send);
        assert_eq!(ui.state::<Line>().text.get_untracked(), "");
        assert!(!take(ui, &serde_json::json!({"type": "notice", "text": "Synced.", "toast": true}), &send));
    }
}
