//! The agent's question before a call that needs a yes: what it would do (and what else the call was asked with:
//! the call that waits has no card of its own while its question is in the thread), how a command waits, Laya's
//! reading of it, and Allow, Always for this session (unless it asks every time), Deny. Answered, a plain Allow
//! leaves nothing (the call's own line says it ran) unless Laya read the call as risky, which leaves the row 'Allowed
//! ...' as a record; Always leaves a row, a standing grant; Deny leaves a row too ('Denied ...'), but where the call
//! it asked about says itself that it was not allowed ("Run ls -la · Not allowed"): the record is that line, once
//! (a call Laya read as risky keeps the row too, with its reading).

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{FlexWrap, Style, TextOverflow};
use floem::views::{Decorators, dyn_container, empty, h_stack, label, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::calls::State;
use super::control;
use crate::colors::Colors;
use crate::icons::icon;
use crate::model::Kind;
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
            tool,
        }
    }

    /// What the call was asked with that the question does not say already (its subject, how a command waits): an
    /// edit's text, a command's other options. Null when there is none.
    pub fn more(&self) -> Value {
        match self.arguments.as_object() {
            Some(o) => {
                let rest: serde_json::Map<String, Value> = o
                    .iter()
                    .filter(|(k, v)| {
                        v.as_str() != Some(self.subject.as_str())
                            && !matches!(k.as_str(), "no_time_limit" | "background")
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

/// Whether a Deny's row is said by its call's own line already: the call it asked about (the last before it in the
/// thread of its tool and subject; `before`, nearest first, each call's tool, subject and where it stands) stands as
/// not allowed, which its line says in every mode ("Run ls -la · Not allowed", pinned when its line is closed or
/// hidden). A question with no such call (one a sub-agent's call asked, a call that failed) keeps its row, and so
/// does one Laya read as risky (`Risk::asks`): what was refused stays on record with its reading, as a risky Allow.
pub fn said_by_call<'a>(
    answer: Option<&str>,
    asked: &Asked,
    before: impl IntoIterator<Item = (&'a str, &'a str, State)>,
) -> bool {
    answer == Some("no")
        && asked.tool != "task"
        && !asked.risk.is_some_and(|r| r.asks())
        && before
            .into_iter()
            .find(|(tool, subject, _)| *tool == asked.tool && plain(subject) == asked.subject)
            .is_some_and(|(_, _, state)| state == State::Denied)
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
    let risk = asked.risk;
    let of = asked.clone();
    // A Deny whose call says it was not allowed leaves no row of its own: the thread is read only once it is a Deny.
    let row = create_memo(move |_| {
        let now = answer.get();
        leaves_row(now.as_deref(), risk) && !(now.as_deref() == Some("no") && denied_by_call(ui, answer, &of))
    });
    dyn_container(
        move || answered.get(),
        move |done| {
            if done {
                line(ui, asked.clone(), answer).into_any()
            } else {
                whole(ui, send.clone(), id, asked.clone()).into_any()
            }
        },
    )
    .style(move |s| s.width_full().min_width(0.0).apply_if(!row.get(), |s| s.hide()))
}

/// Whether the call a Deny (its answer `me`) asked about says so itself (`said_by_call`): the calls before the question
/// in the thread, back to its turn's request. Tracked.
fn denied_by_call(ui: Ui, me: RwSignal<Option<String>>, asked: &Asked) -> bool {
    let running = ui.running.get();
    ui.items.with(|l| {
        let Some(at) = l.iter().position(|i| matches!(&i.kind, Kind::Ask { answer, .. } if *answer == me)) else {
            return false;
        };
        let mut before: Vec<(String, String, State)> = Vec::new();
        for i in l[..at].iter().rev().take_while(|i| !i.begins_turn()) {
            if let Kind::Assistant(a) = &i.kind {
                a.tools.with(|ts| {
                    before.extend(
                        ts.iter().rev().map(|t| (t.name.clone(), t.subject.clone(), super::calls::state(t, running))),
                    )
                });
            }
        }
        said_by_call(Some("no"), asked, before.iter().map(|(n, s, st)| (n.as_str(), s.as_str(), *st)))
    })
}

/// What the question asks about: its title, the subject, how a command waits and Laya's reading of it.
fn about(ui: Ui, asked: &Asked) -> Vec<AnyView> {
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
    ]
}

/// The question that waits.
fn whole(ui: Ui, send: Send, id: u64, asked: Asked) -> impl IntoView {
    let t = ui.colors;
    let reply = move |a: &'static str| {
        let send = send.clone();
        move || send(json!({"type": "answer", "id": id, "answer": a}))
    };
    let mut parts = about(ui, &asked);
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
fn framed(s: Style, c: &Colors) -> Style {
    let s =
        s.width_full().min_width(0.0).gap(10.0).padding(look::GAP_LG).border_radius(look::R_LG).background(c.widget);
    look::lift(s, c, look::Lift::Low)
}

/// The question answered.
fn line(ui: Ui, asked: Asked, answer: RwSignal<Option<String>>) -> impl IntoView {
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
            let mut parts = about(ui, &asked);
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
        "ask" => ui.push(Kind::Ask {
            id: m["id"].as_u64().unwrap_or(0),
            asked: Asked::of(m),
            answer: ui.scope.create_rw_signal(None),
        }),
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
        let asked = Asked { tool: "run_shell".into(), subject: "ls -la".into(), ..Asked::default() };
        let said = |answer: &str, before: &[(&'static str, &'static str, State)]| {
            said_by_call(Some(answer), &asked, before.iter().copied())
        };
        assert!(said("no", &[("run_shell", "ls -la", State::Denied)]), "the call's line says it");
        assert!(said(
            "no",
            &[("read_file", "a.rs", State::Done), ("run_shell", "[no time limit] ls -la", State::Denied)]
        ));
        // The nearest call of its tool and subject is the one it asked about.
        assert!(!said("no", &[("run_shell", "ls -la", State::Failed), ("run_shell", "ls -la", State::Denied)]));
        assert!(!said("no", &[("run_shell", "ls -la", State::Done)]));
        assert!(!said("no", &[("run_shell", "ls", State::Denied)]), "another subject");
        assert!(!said("no", &[]), "no call of its own in the thread (a sub-agent's): the row stays");
        for a in ["always", "yes", "gone", "mode"] {
            assert!(!said(a, &[("run_shell", "ls -la", State::Denied)]), "{a}");
        }
        assert!(!said_by_call(None, &asked, [("run_shell", "ls -la", State::Denied)]), "waiting: the whole card");
        // Read as risky, the question's row stays: Laya's reading of what was refused is on record (as a risky Allow).
        let risky = Asked { risk: Some(Risk { destructive: 0.96, outside: 0.0, network: 0.0 }), ..asked.clone() };
        assert!(!said_by_call(Some("no"), &risky, [("run_shell", "ls -la", State::Denied)]), "risky");
        // A sub-agent's call draws its own line (the Tasks view's), not 'Not allowed'.
        let task = Asked { tool: "task".into(), ..asked.clone() };
        assert!(!said_by_call(Some("no"), &task, [("task", "ls -la", State::Denied)]), "a sub-agent's call");
    }

    #[test]
    fn a_deny_in_the_thread_is_said_by_its_call_once_that_ends_not_allowed() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        let question = |id: u64| {
            ui.items.with_untracked(|l| {
                l.iter().find_map(|i| match &i.kind {
                    Kind::Ask { id: a, asked, answer } if *a == id => Some((asked.clone(), *answer)),
                    _ => None,
                })
            })
        };
        take(json!({"type": "user", "text": "please run it", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "tool_waiting", "id": "c1", "name": "run_shell", "subject": "ls -la"}));
        take(json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls -la", "title": "Run this command?"}));
        let (asked, answer) = question(3).expect("the question");
        take(json!({"type": "answered", "id": 3, "answer": "no"}));
        assert!(!denied_by_call(ui, answer, &asked), "the call has not ended: the question's row says it");
        take(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "subject": "ls -la", "ok": false,
                    "status": "denied", "text": "The person said no to this call"}));
        assert!(denied_by_call(ui, answer, &asked), "its call's line says it was not allowed");
        // A question whose call is not in the thread (a sub-agent's) keeps its row.
        take(json!({"type": "ask", "id": 4, "tool": "run_shell", "subject": "make", "title": "Run this command?"}));
        let (asked, answer) = question(4).expect("the question");
        take(json!({"type": "answered", "id": 4, "answer": "no"}));
        assert!(!denied_by_call(ui, answer, &asked));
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
