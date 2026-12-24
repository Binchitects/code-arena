//! The agent's question before a call that needs a yes: what it would do (and what else the call was asked with:
//! the call that waits has no card of its own while its question is in the thread), how a command waits, Laya's
//! reading of it, and Allow, Always for this session (unless it asks every time), Deny. Answered, a plain Allow
//! leaves nothing (the call's own line says it ran) unless Laya read the call as risky, which leaves the row 'Allowed
//! ...' as a record; Always leaves a row, a standing grant; Deny leaves a row too ('Denied ...'), but where the call
//! it asked about says itself that it was not allowed ("Run ls -la · Not allowed"): the record is that line, once
//! (a call Laya read as risky keeps the row too, with its reading).

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{FlexWrap, Style, TextOverflow};
use floem::views::{Decorators, dyn_container, empty, h_stack, label, scroll, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::calls::State;
use super::control;
use crate::colors::Colors;
use crate::icons::icon;
use crate::model::{EditDiff, Item, Kind, Tool};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, bold, button, look};

/// From this likelihood on, Laya's line is a warning (the driver asks even in yolo then).
const RISKY: f64 = 0.6;

/// Laya's reading of a command, each from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Risk {
    pub destructive: f64,
    pub outside: f64,
    pub network: f64,
}

impl Risk {
    fn of(v: &Value) -> Option<Risk> {
        let f = |k: &str| v[k].as_f64().unwrap_or(0.0);
        v.is_object().then(|| Risk { destructive: f("destructive"), outside: f("outside"), network: f("network") })
    }

    /// Whether any likelihood is 60% or more.
    pub fn asks(&self) -> bool {
        self.destructive >= RISKY || self.outside >= RISKY || self.network >= RISKY
    }

    /// "Laya: destructive 96%, outside the workspace 93%, network 3%".
    pub fn line(&self) -> String {
        let pc = |v: f64| (v.clamp(0.0, 1.0) * 100.0).round() as u32;
        format!(
            "Laya: destructive {}%, outside the workspace {}%, network {}%",
            pc(self.destructive),
            pc(self.outside),
            pc(self.network)
        )
    }
}

/// One change of an edit that is asked about, as the driver worked it out (`change`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    /// What is said over its lines: the place where it is named by line, whether it is a new file or every place with
    /// that text, and what the new text is where it was not compared with the file.
    pub heads: Vec<String>,
    pub diff: EditDiff,
}

impl Change {
    /// The changes of a question; none when one of them cannot be read (its arguments are shown then).
    fn all(v: &Value) -> Vec<Change> {
        let one = |v: &Value| {
            let diff = EditDiff::from_json(v).filter(|_| v["lines"].is_array())?;
            let at = v["at"].as_str().map(|at| format!("line {at}"));
            let made = diff.created.then(|| "New file:".to_string());
            let everywhere = (v["everywhere"] == true).then(|| "In every place that has this text:".to_string());
            // Of one of several files: its name, then why its lines are not shown.
            let note = v["note"].as_str().into_iter().flat_map(str::lines).map(str::to_string);
            let same = (diff.lines.is_empty() && diff.more == 0).then(|| "No line changes.".to_string());
            let before = [at, made, everywhere].into_iter().flatten();
            Some(Change { heads: before.chain(note).chain(same).collect(), diff })
        };
        v.as_array().and_then(|l| l.iter().map(one).collect::<Option<Vec<_>>>()).unwrap_or_default()
    }
}

/// The arguments of an edit that its changes show in their stead.
const IN_CHANGE: &[&str] =
    &["edits", "old_string", "new_string", "content", "source", "tag", "read_tag", "first", "at", "numbered"];

/// A question as the driver put it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Asked {
    pub tool: String,
    /// What the call is about, past how a command waits.
    pub subject: String,
    pub title: String,
    /// What "always" would spare; `None` when the call asks every time (and no Always is offered).
    pub always: Option<String>,
    pub risk: Option<Risk>,
    pub timeless: bool,
    pub background: bool,
    /// What the call was asked with (null: not said).
    pub arguments: Value,
    /// What an edit would change (none: no edit, or a driver that does not say it).
    pub change: Vec<Change>,
    /// The call in the thread that waits on this question: its step's calls and its place there (`waiting_call`;
    /// none: a sub-agent's, which the thread does not show as waiting).
    pub call: Option<(RwSignal<Vec<Tool>>, usize)>,
}

impl Asked {
    pub fn of(m: &Value) -> Asked {
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let tool = s("tool");
        let subject = plain(&s("subject")).to_string();
        let title = s("title");
        Asked {
            title,
            subject,
            always: m["always"].as_str().filter(|a| !a.is_empty()).map(str::to_string),
            risk: Risk::of(&m["risk"]),
            timeless: m["timeless"] == true,
            background: m["background"] == true,
            arguments: m["arguments"].clone(),
            change: Change::all(&m["change"]),
            call: None,
            tool,
        }
    }

    /// What the call was asked with that the question does not say already (its subject, how a command waits): an
    /// edit's text where its changes are not shown, a command's other options. Null when there is none.
    pub fn more(&self) -> Value {
        match self.arguments.as_object() {
            Some(o) => {
                let rest: serde_json::Map<String, Value> = o
                    .iter()
                    .filter(|(k, v)| {
                        v.as_str() != Some(self.subject.as_str())
                            && !matches!(k.as_str(), "no_time_limit" | "background")
                            && (self.change.is_empty() || !IN_CHANGE.contains(&k.as_str()))
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if rest.is_empty() { Value::Null } else { Value::Object(rest) }
            }
            None => self.arguments.clone(),
        }
    }

    /// How the command waits: "With no time limit", "In the background"; none for the rest.
    pub fn waits(&self) -> Option<&'static str> {
        if self.background {
            Some("In the background")
        } else if self.timeless {
            Some("With no time limit")
        } else {
            None
        }
    }
}

/// A call's subject past how a command waits, which the question says on a line of its own.
pub fn plain(subject: &str) -> &str {
    ["[no time limit] ", "[in the background] "].iter().find_map(|p| subject.strip_prefix(p)).unwrap_or(subject)
}

/// What the card says once answered (a plain Allow of a call not read as risky leaves no row: `leaves_row`).
pub fn said(answer: &str) -> &'static str {
    match answer {
        "no" => "Denied",
        "always" => "Always allowed for this session:",
        "yes" => "Allowed",
        "gone" => "No longer asked: the turn ended",
        "mode" => "No longer asked: the mode now refuses it",
        _ => "",
    }
}

/// Whether an answered question leaves a row in the thread: all but a plain Allow, whose call's line says it ran; a
/// plain Allow of a call Laya read as risky (`Risk::asks`) leaves one too, so what was let through stays on record.
pub fn leaves_row(answer: Option<&str>, risk: Option<Risk>) -> bool {
    answer != Some("yes") || risk.is_some_and(|r| r.asks())
}

/// The call that waits on a question as it comes: the nearest in its turn of its tool and subject that waits, has not
/// ended and has no earlier question's claim on it, by its step's calls and its place there. The agent's own call is
/// said to wait just before its question (`tool_waiting`); a sub-agent's never is.
fn waiting_call(ui: Ui, asked: &Asked) -> Option<(RwSignal<Vec<Tool>>, usize)> {
    ui.items.with_untracked(|l| {
        let turn = &l[l.iter().rposition(Item::begins_turn).map_or(0, |n| n + 1)..];
        let claimed =
            |call| turn.iter().any(|i| matches!(&i.kind, Kind::Ask { asked, .. } if asked.call == Some(call)));
        turn.iter().rev().find_map(|i| {
            let Kind::Assistant(a) = &i.kind else { return None };
            let waits = |t: &Tool| {
                !t.done && t.status == "waiting" && t.name == asked.tool && plain(&t.subject) == asked.subject
            };
            a.tools.with_untracked(|ts| {
                (0..ts.len()).rev().find(|&n| waits(&ts[n]) && !claimed((a.tools, n))).map(|n| (a.tools, n))
            })
        })
    })
}

/// Whether the call a Deny asked about says so itself: it stands as not allowed, which its line says in every mode
/// ("Run ls -la · Not allowed", pinned when its line is closed or hidden). A question with no call waiting on it (a
/// sub-agent's) keeps its row, and so does one Laya read as risky (`Risk::asks`): what was refused stays on record with
/// its reading, as a risky Allow. A `task` call draws its own line (the Tasks view's), not 'Not allowed'. Tracked.
fn denied_by_call(ui: Ui, asked: &Asked) -> bool {
    if asked.tool == "task" || asked.risk.is_some_and(|r| r.asks()) {
        return false;
    }
    let Some((tools, n)) = asked.call else { return false };
    let running = ui.running.get();
    tools.try_with(|ts| ts.and_then(|ts| ts.get(n)).is_some_and(|t| super::calls::state(t, running) == State::Denied))
}

/// Whether the question's card is drawn: all but an answer that leaves no row (`leaves_row`), and a Deny its call says
/// already (`denied_by_call`: the thread is read only once it is a Deny). Tracked.
fn shows_row(ui: Ui, answer: Option<&str>, asked: &Asked) -> bool {
    leaves_row(answer, asked.risk) && !(answer == Some("no") && denied_by_call(ui, asked))
}

/// The codicon of an answered question's line: allowed, denied, or no longer asked.
fn mark(answer: &str) -> &'static str {
    match answer {
        "yes" | "always" => "check",
        "no" => "circle-slash",
        _ => "info",
    }
}

/// The question's card: whole while it waits for the person; answered, one line (what was said and what it was
/// about) that opens to the question again, or nothing after a plain Allow of a call not read as risky.
pub(super) fn card(ui: Ui, send: Send, id: u64, asked: Asked, answer: RwSignal<Option<String>>) -> impl IntoView {
    let answered = create_memo(move |_| answer.with(Option::is_some));
    let of = asked.clone();
    let row = create_memo(move |_| shows_row(ui, answer.get().as_deref(), &of));
    dyn_container(
        move || answered.get(),
        move |done| {
            if done {
                line(ui, send.clone(), asked.clone(), answer).into_any()
            } else {
                whole(ui, send.clone(), id, asked.clone()).into_any()
            }
        },
    )
    .style(move |s| s.width_full().min_width(0.0).apply_if(!row.get(), |s| s.hide()))
}

/// What the question asks about: its title, the subject, how a command waits and Laya's reading of it.
fn about(ui: Ui, send: &Send, asked: &Asked) -> Vec<AnyView> {
    let t = ui.colors;
    let Asked { title, subject, risk, .. } = asked.clone();
    let more = asked.more();
    let waits = asked.waits();
    let laya = risk.map(|r| (r.line(), r.asks()));
    let (laya_text, laya_warns) = laya.clone().unwrap_or_default();
    vec![
        label(move || title.clone())
            .style(move |s| bold(s).line_height(1.4).color(t.get().fg).text_overflow(TextOverflow::Wrap))
            .into_any(),
        label(move || subject.clone())
            .style(move |s| {
                let c = t.get();
                s.font_family(MONO_FONT.clone())
                    .font_size(look::TEXT_SM)
                    .padding(look::GAP)
                    .border_radius(look::R_SM)
                    .background(c.code)
                    .text_overflow(TextOverflow::Wrap)
            })
            .into_any(),
        h_stack((icon("watch", 14.0).style(move |s| s.color(t.get().desc)), label(move || waits.unwrap_or_default())))
            .style(move |s| s.gap(6.0).items_center().color(t.get().desc).apply_if(waits.is_none(), |s| s.hide()))
            .into_any(),
        h_stack((
            icon(if laya_warns { "warning" } else { "shield" }, 14.0)
                .style(move |s| s.apply_if(laya_warns, |s| s.color(t.get().warning))),
            label(move || laya_text.clone())
                .style(|s| s.line_height(1.4).text_overflow(TextOverflow::Wrap).min_width(0.0)),
        ))
        .style(move |s| s.gap(6.0).items_center().color(t.get().desc).apply_if(laya.is_none(), |s| s.hide()))
        .into_any(),
        super::tools::arguments(ui, &asked.tool, &more),
        changes(ui, send, &asked.change),
    ]
}

/// How high one change's lines are at most, in pixels.
const MOST_HIGH: f64 = 420.0;

/// What an edit would change: each change's lines, red out and green in, under what is said of it. Several scroll as one,
/// as there may be one for each of many files.
fn changes(ui: Ui, send: &Send, all: &[Change]) -> AnyView {
    let t = ui.colors;
    let mut parts: Vec<AnyView> = Vec::new();
    for change in all {
        for head in change.heads.clone() {
            parts.push(
                label(move || head.clone())
                    .style(move |s| {
                        s.font_size(look::TEXT_SM).color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0)
                    })
                    .into_any(),
            );
        }
        if !change.diff.lines.is_empty() || change.diff.more > 0 {
            parts.push(super::diffs::lines(ui, send.clone(), &change.diff, true).into_any());
        }
    }
    let none = parts.is_empty();
    // Long ones scroll: Allow and Deny stay near what is said of them.
    scroll(v_stack_from_iter(parts).style(|s| s.gap(6.0).width_full().min_width(0.0)))
        .style(move |s| s.max_height(MOST_HIGH).width_full().min_width(0.0).apply_if(none, |s| s.hide()))
        .into_any()
}

/// The question that waits.
fn whole(ui: Ui, send: Send, id: u64, asked: Asked) -> impl IntoView {
    let t = ui.colors;
    let send_about = send.clone();
    let reply = move |a: &'static str| {
        let send = send.clone();
        move || send(json!({"type": "answer", "id": id, "answer": a}))
    };
    let mut parts = about(ui, &send_about, &asked);
    let offers_always = asked.always.is_some();
    let always_text = asked.always.unwrap_or_default();
    parts.push(
        h_stack((
            button(t, "Allow", true, reply("yes")),
            button(t, "Always for this session", false, reply("always"))
                .style(move |s| s.apply_if(!offers_always, |s| s.hide())),
            button(t, "Deny", false, reply("no")),
        ))
        // Close enough for the three to share a row at the panel's default width; narrower, they wrap.
        .style(|s| s.gap(look::GAP_SM).flex_wrap(FlexWrap::Wrap))
        .into_any(),
    );
    parts.push(
        label(move || always_text.clone())
            .style(move |s| spares(s, &t.get()).apply_if(!offers_always, |s| s.hide()))
            .into_any(),
    );
    v_stack_from_iter(parts).style(move |s| framed(s, &t.get()))
}

/// What "always" spares, under the buttons.
fn spares(s: Style, c: &Colors) -> Style {
    s.font_size(look::TEXT_SM).line_height(1.4).color(c.desc).text_overflow(TextOverflow::Wrap)
}

/// A calm card: filled and lifted a little, no border.
pub(super) fn framed(s: Style, c: &Colors) -> Style {
    let s =
        s.width_full().min_width(0.0).gap(10.0).padding(look::GAP_LG).border_radius(look::R_LG).background(c.widget);
    look::lift(s, c, look::Lift::Low)
}

/// The question answered.
fn line(ui: Ui, send: Send, asked: Asked, answer: RwSignal<Option<String>>) -> impl IntoView {
    let t = ui.colors;
    let open = create_rw_signal(false);
    let now = move || answer.get().unwrap_or_default();
    let subject = asked.subject.lines().next().unwrap_or_default().to_string();
    let head = h_stack((
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)),
        dyn_container(move || mark(&now()), |name| icon(name, 14.0))
            .style(move |s| s.apply_if(now() == "no", |s| s.color(t.get().error))),
        label(move || said(&now())).style(|s| s.flex_shrink(0.0_f32)),
        label(move || subject.clone())
            .style(|s| s.font_family(MONO_FONT.clone()).font_size(look::TEXT_SM).text_ellipsis().min_width(0.0)),
    ));
    let head = control(t, head, move || open.update(|o| *o = !*o))
        .style(move |s| look::quiet_row(s, &t.get()).gap(6.0).width_full().min_width(0.0));
    let more = dyn_container(
        move || open.get(),
        move |o| {
            if !o {
                return empty().into_any();
            }
            // A standing grant says what it spares, as it was offered.
            let mut parts = about(ui, &send, &asked);
            if let Some(always) = asked.always.clone().filter(|_| now() == "always") {
                parts.push(label(move || always.clone()).style(move |s| spares(s, &t.get())).into_any());
            }
            v_stack_from_iter(parts).style(move |s| framed(s, &t.get())).into_any()
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    v_stack((head, more)).style(move |s| s.width_full().min_width(0.0).gap(look::GAP_SM))
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are the agent's question (asked, answered), taken in. Never taken away from the rest of
/// the window (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "ask" => {
            let mut asked = Asked::of(m);
            asked.call = waiting_call(ui, &asked);
            ui.push(Kind::Ask { id: m["id"].as_u64().unwrap_or(0), asked, answer: ui.scope.create_rw_signal(None) })
        }
        "answered" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let said = m["answer"].as_str().unwrap_or("").to_string();
            ui.items.with_untracked(|l| {
                for i in l {
                    if let Kind::Ask { id: a, answer, .. } = &i.kind
                        && *a == id
                        && answer.with_untracked(|v| v.as_deref() != Some(said.as_str()))
                    {
                        answer.set(Some(said.clone()));
                    }
                }
            });
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_risky_command_says_lays_reading_and_offers_no_always() {
        let m = json!({"type": "ask", "id": 4, "tool": "run_shell", "subject": "[no time limit] rm -rf ../build",
                       "title": "Run this command?", "arguments": {"command": "rm -rf ../build"}, "always": null,
                       "risk": {"destructive": 0.96, "outside": 0.93, "network": 0.03},
                       "timeless": true, "background": false});
        let a = Asked::of(&m);
        assert_eq!((a.title.as_str(), a.subject.as_str()), ("Run this command?", "rm -rf ../build"));
        assert_eq!(a.always, None);
        assert_eq!(a.waits(), Some("With no time limit"));
        let r = a.risk.expect("a reading");
        assert_eq!(r.line(), "Laya: destructive 96%, outside the workspace 93%, network 3%");
        assert!(r.asks());
    }

    #[test]
    fn an_edit_shows_its_changes_as_rows_and_none_of_the_arguments_they_are_made_of() {
        let mut m = json!({"type": "ask", "id": 5, "tool": "edit_file", "subject": "a.rs",
            "arguments": {"path": "a.rs", "tag": "k7fd", "replace_all": true,
                          "edits": [{"at": "4-5", "first": "one", "old_string": "one\ntwo\n", "new_string": "2\n"}]},
            "change": [{"at": "4-5", "path": "a.rs", "added": 1, "removed": 2, "created": false, "more": 0,
                        "lines": [["-", 4, 0, "one"], ["-", 5, 0, "two"], ["…", 0, 0, ""], ["+", 0, 4, "2"]]},
                       {"path": "a.rs", "created": true, "everywhere": true, "note": "Not compared.", "lines": [], "more": 0}]});
        let a = Asked::of(&m);
        assert_eq!(a.more(), json!({"replace_all": true}));
        assert_eq!(a.change[0].heads, ["line 4-5"]);
        let rows = super::super::diffs::rows(&a.change[0].diff);
        assert_eq!((rows.len(), &rows[2]), (4, &super::super::diffs::Row::Gap));
        let heads = ["New file:", "In every place that has this text:", "Not compared.", "No line changes."];
        assert_eq!(a.change[1].heads, heads);
        // Drawn in the card that waits, and in the answered row opened again.
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        assert_eq!(about(ui, &send, &a).len(), 6);
        // An older driver, or a change that cannot be read: the arguments as before.
        for change in [Value::Null, json!([]), json!([{"lines": []}, 3]), json!("x")] {
            m["change"] = change;
            let a = Asked::of(&m);
            assert!(a.change.is_empty());
            assert!(a.more()["edits"].is_array() && a.more()["tag"] == "k7fd");
        }
    }

    #[test]
    fn an_edit_offers_always_with_what_it_spares() {
        let m = json!({"type": "ask", "id": 5, "tool": "edit_file", "subject": "a.rs",
                       "title": "Allow edit_file to change this file?",
                       "always": "Always for this session: no more questions about file edits.", "risk": null});
        let a = Asked::of(&m);
        assert_eq!(a.always.as_deref(), Some("Always for this session: no more questions about file edits."));
        assert_eq!((a.risk, a.waits()), (None, None));
        let bg =
            Asked::of(&json!({"tool": "run_shell", "subject": "[in the background] npm run dev", "background": true}));
        assert_eq!(
            (bg.subject.as_str(), bg.waits(), bg.title.is_empty()),
            ("npm run dev", Some("In the background"), true)
        );
        assert!(!Risk { destructive: 0.59, outside: 0.0, network: 0.1 }.asks());
        assert_eq!(said("always"), "Always allowed for this session:");
        assert_eq!(said("mode"), "No longer asked: the mode now refuses it");
        assert_eq!(["yes", "no", "gone"].map(mark), ["check", "circle-slash", "info"]);
    }

    #[test]
    fn a_plain_allow_leaves_no_row_unless_the_call_was_read_as_risky_and_always_or_deny_does() {
        let calm = Some(Risk { destructive: 0.59, outside: 0.1, network: 0.0 });
        let risky = Some(Risk { destructive: 0.96, outside: 0.93, network: 0.03 });
        assert!(!leaves_row(Some("yes"), None), "the call's own line says it ran");
        assert!(!leaves_row(Some("yes"), calm), "read, not risky: the call's own line says it ran");
        // Read as risky (the driver asks even in yolo then): what was let through stays on record.
        assert!(leaves_row(Some("yes"), risky), "a risky call allowed leaves its row");
        assert_eq!(said("yes"), "Allowed");
        for risk in [None, calm, risky] {
            for a in ["always", "no", "gone", "mode"] {
                assert!(leaves_row(Some(a), risk), "{a}");
            }
            assert!(leaves_row(None, risk), "waiting: the whole card");
        }
        // Always says its scope: for this session only.
        assert_eq!((said("always"), said("no")), ("Always allowed for this session:", "Denied"));
    }

    #[test]
    fn a_deny_leaves_no_row_of_its_own_where_its_call_says_it_was_not_allowed() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        let question = |id: u64| {
            ui.items
                .with_untracked(|l| {
                    l.iter().find_map(|i| match &i.kind {
                        Kind::Ask { id: a, asked, .. } if *a == id => Some(asked.clone()),
                        _ => None,
                    })
                })
                .expect("the question")
        };
        let waits = |call: &str, name: &str, subject: &str| {
            take(json!({"type": "tool_waiting", "id": call, "name": name, "subject": subject}))
        };
        let asks = |id: u64, tool: &str, subject: &str, risk: Value| {
            take(json!({"type": "ask", "id": id, "tool": tool, "subject": subject, "risk": risk}))
        };
        let denied =
            |call: &str| take(json!({"type": "tool_end", "id": call, "ok": false, "status": "denied", "text": "no"}));
        let row = |id: u64, answer: &str| shows_row(ui, Some(answer), &question(id));
        take(json!({"type": "user", "text": "please run it", "q": 1}));
        take(json!({"type": "turn_start"}));
        waits("c1", "run_shell", "[no time limit] ls -la");
        asks(1, "run_shell", "[no time limit] ls -la", Value::Null);
        assert!(row(1, "no"), "the call has not ended: the question's row says it");
        denied("c1");
        assert!(!row(1, "no"), "its call's line says it was not allowed");
        for a in ["always", "gone", "mode"] {
            assert!(row(1, a), "{a}");
        }
        // The agent's own `make` is refused; a sub-agent asks to run the same, before that call ends and after it: no
        // call waits for its questions, so both refusals stay said.
        waits("c2", "run_shell", "make");
        asks(2, "run_shell", "make", Value::Null);
        asks(3, "run_shell", "make", Value::Null);
        denied("c2");
        asks(4, "run_shell", "make", Value::Null);
        assert!(!row(2, "no"), "the agent's own call says it");
        assert!(row(3, "no") && row(4, "no"), "a sub-agent's: the row stays");
        // Read as risky, the question's row stays: Laya's reading of what was refused is on record (as a risky Allow).
        waits("c3", "run_shell", "rm -rf ..");
        asks(5, "run_shell", "rm -rf ..", json!({"destructive": 0.96, "outside": 0.0, "network": 0.0}));
        denied("c3");
        assert!(row(5, "no"), "risky");
        // A sub-agent's call draws its own line (the Tasks view's), not 'Not allowed'.
        waits("c4", "task", "look around");
        asks(6, "task", "look around", Value::Null);
        denied("c4");
        assert!(row(6, "no"), "a task call");
    }

    #[test]
    fn the_question_shows_what_the_call_was_asked_with_that_it_does_not_say_itself() {
        let ask = |subject: &str, arguments: Value| {
            Asked::of(&json!({"type": "ask", "tool": "run_shell", "subject": subject, "arguments": arguments}))
        };
        // A command: the question says it and how it waits, so nothing more.
        assert_eq!(ask("[no time limit] make", json!({"command": "make", "no_time_limit": true})).more(), Value::Null);
        assert_eq!(ask("ls", json!({"command": "ls"})).more(), Value::Null);
        assert_eq!(ask("ls", Value::Null).more(), Value::Null);
        // Another option of a command, an edit's text: said in the card, once.
        assert_eq!(ask("ls", json!({"command": "ls", "timeout": 5})).more(), json!({"timeout": 5}));
        let edit = Asked::of(&json!({"tool": "edit_file", "subject": "a.rs",
                                     "arguments": {"path": "a.rs", "old_string": "a", "new_string": "b"}}));
        assert_eq!(edit.more(), json!({"old_string": "a", "new_string": "b"}));
    }
}
