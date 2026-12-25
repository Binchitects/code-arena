//! What the PET's window shows (`pet.rs` holds the window itself): its title, the character, the quick task and the
//! jobs at work, and the driver's word on the quick task.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use floem::reactive::{SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, drag_window_area, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::{Pet, close, show_main, sprite};
use crate::commands;
use crate::icons::icon;
use crate::jobs::{Job, Jobs};
use crate::state::{Send, Ui};
use crate::widgets::form;
use crate::widgets::{MONO_FONT, action, caps};

thread_local! {
    /// The number of the PET's last quick task, which its reply's key carries.
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

/// The jobs it shows: those at work, as listed (newest first).
pub fn at_work(all: &[Job]) -> Vec<Job> {
    all.iter().filter(|j| crate::automation::at_work(j)).cloned().collect()
}

/// What its Start sends: the Tasks view's own message, as typed (the driver says when it may not start), with the
/// key its reply comes back with.
pub fn quick_task(prompt: &str, edits: bool, n: u64) -> Option<Value> {
    let mut m = crate::tasks_panel::start_message(prompt, "", "", edits)?;
    m["key"] = json!(format!("pet:{n}"));
    Some(m)
}

fn start(ui: Ui, send: &Send) {
    let p = ui.state::<Pet>();
    if p.busy.get_untracked() {
        return;
    }
    let n = ASKED.with(|a| a.get() + 1);
    if let Some(m) = quick_task(&p.prompt.get_untracked(), p.edits.get_untracked(), n) {
        ASKED.with(|a| a.set(n));
        p.busy.set(true);
        send(m);
    }
}

/// The driver's word on its last quick task: what it said, and whether it started (its words then go).
fn heard(ui: Ui, m: &Value) {
    let p = ui.state::<Pet>();
    p.busy.set(false);
    match (m["error"].as_str(), m["text"].as_str()) {
        (Some(e), _) => p.said.set(Some((true, e.to_string()))),
        (None, text) => {
            p.said.set(Some((false, text.unwrap_or("Started.").to_string())));
            p.prompt.set(String::new());
        }
    }
}

/// A job opened where the IDE shows it, the main window brought to the front first: a schedule's or an Arena run
/// as its row of Runs (the Automation view's), opened; a background task in the Tasks view (`job_open`); the others
/// (a command, a task, a debug session, a loop) have no place of their own there, and only the main window is shown.
fn open_job(ui: Ui, send: &Send, j: &Job) {
    if super::face::is_card() {
        return super::face::open_job(ui, send, j);
    }
    show_main(ui);
    match j.kind.as_str() {
        "schedule" | "arena" => crate::automation::show_run(ui, send, j),
        _ => send(json!({"type": "job_open", "id": j.id})),
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What a job's row shows under its question: what the call was asked with (what Allow once lets run, as the Runs
/// row shows it; with the main window hidden, the PET is the only place it is seen), and the answers, yes then no,
/// where it can be answered here.
fn under_question(j: &Job) -> (Option<String>, Option<(Value, Value)>) {
    let answers = crate::automation::answer_message(j, true).zip(crate::automation::answer_message(j, false));
    let answers = answers.filter(|_| cfg!(test) || !super::on_x11());
    (crate::automation::asked_with(j), answers)
}

/// What a job's row is drawn from, so it is drawn again when any of it changes: what the call was asked with too.
fn row_key(j: &Job) -> String {
    format!("{}|{}|{:?}|{:?}|{:?}", j.id, j.state, j.ask, j.question, crate::automation::asked_with(j))
}

/// A row's small lines, wrapped, as the Runs row's are.
fn small(s: floem::style::Style) -> floem::style::Style {
    s.font_size(12.0).line_height(1.4).padding_left(20.0).min_width(0.0).text_overflow(TextOverflow::Wrap)
}

/// A job's row: where it stands, what it waits on and what the call was asked with, with Allow once and Deny, and
/// Open.
fn row(ui: Ui, send: Send, j: Job) -> AnyView {
    let t = ui.colors;
    let line = crate::automation::state_line(&j, now_ms());
    let question = j.question.clone().unwrap_or_default();
    let waits = j.state == "waiting";
    let (asked, answers) = under_question(&j);
    let no_asked = asked.is_none();
    let asked = asked.unwrap_or_default();
    let answers: AnyView = match answers {
        Some((yes, no)) => {
            let (s1, s2) = (send.clone(), send.clone());
            h_stack((
                form::button(ui, || "Allow once".into(), true, || true, move || s1(yes.clone())),
                form::button(ui, || "Deny".into(), false, || true, move || s2(no.clone())),
            ))
            .style(|s| s.gap(6.0).padding_top(4.0))
            .into_any()
        }
        _ => empty().into_any(),
    };
    let opens = send.clone();
    let title = j.title.clone();
    v_stack((
        h_stack((
            icon(crate::automation::state_icon(&j.state), 14.0).style(move |s| s.color(t.get().icon)),
            label(move || title.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
            action(t, "go-to-file", move || open_job(ui, &opens, &j)),
        ))
        .style(|s| s.gap(6.0).items_center().width_full()),
        label(move || line.clone()).style(move |s| {
            let c = t.get();
            small(s).color(if waits { c.warning } else { c.desc })
        }),
        label(move || question.clone()).style(move |s| small(s).apply_if(!waits, |s| s.hide())),
        label(move || asked.clone())
            .style(move |s| small(s).font_family(MONO_FONT.clone()).apply_if(no_asked, |s| s.hide())),
        answers.style(|s| s.padding_left(20.0)),
    ))
    .style(move |s| {
        s.width_full().gap(2.0).padding_horiz(10.0).padding_vert(6.0).hover(|s| s.background(t.get().list_hover))
    })
    .into_any()
}

/// The PET's window: its title (dragged by), the quick task, the jobs at work.
pub(super) fn view(ui: Ui, send: Send) -> impl IntoView {
    let (t, p) = (ui.colors, ui.state::<Pet>());
    let jobs = ui.state::<Jobs>().items;
    let busy = create_memo(move |_| jobs.with(|all| at_work(all)));
    let s_quit = send.clone();
    let title = h_stack((
        drag_window_area(
            label(|| "CODE ARENA PET").style(move |s| caps(s).padding_left(10.0).color(t.get().side_title)),
        )
        .style(|s| s.flex_grow(1.0_f32).height_full().items_center()),
        action(t, "window", move || show_main(ui)),
        action(t, "close", {
            let send = send.clone();
            move || close(ui, &send)
        }),
        action(t, "debug-disconnect", move || {
            // The IDE's Exit is asked with its window there; the card's own Quit opens no IDE.
            if !super::face::is_card() {
                show_main(ui);
            }
            commands::run(ui, &s_quit, crate::workbench::QUIT);
        }),
    ))
    .style(move |s| s.height(32.0).width_full().items_center().gap(2.0).padding_right(6.0).selectable(false));
    let go = {
        let send = send.clone();
        move || start(ui, &send)
    };
    let start_button = {
        let go = go.clone();
        form::button(ui, || "Start".into(), true, move || !p.busy.get(), go)
    };
    let by_keys = move || {
        if super::may_start_by_keys(p.edits.get_untracked()) {
            go();
        } else {
            p.said.set(Some((true, "Press Start: this task may change files.".into())));
        }
    };
    let quick = v_stack((
        p.form.input(ui, p.prompt, "A quick task: what to do", by_keys),
        h_stack((
            p.form.checkbox(ui, p.edits, "May change files", "As the mode allows; not in plan mode"),
            start_button,
        ))
        .style(|s| s.gap(8.0).items_start().width_full()),
        label(move || p.said.with(|s| s.as_ref().map(|(_, w)| w.clone()).unwrap_or_default())).style(move |s| {
            let c = t.get();
            let error = p.said.with(|s| s.as_ref().is_some_and(|(e, _)| *e));
            s.font_size(12.0)
                .color(if error { c.error } else { c.desc })
                .apply_if(p.said.with(Option::is_none), |s| s.hide())
        }),
    ))
    .style(|s| s.gap(6.0).padding_horiz(10.0).padding_bottom(8.0).width_full());
    let head = label(move || format!("AT WORK ({})", busy.with(Vec::len)))
        .style(move |s| caps(s).padding_horiz(10.0).padding_vert(4.0).color(t.get().side_title));
    let none = label(|| "Nothing at work.").style(move |s| {
        s.padding_horiz(10.0).font_size(12.0).color(t.get().desc).apply_if(busy.with(|b| !b.is_empty()), |s| s.hide())
    });
    let list = scroll(
        dyn_stack(move || busy.get(), row_key, move |j| row(ui, send.clone(), j)).style(|s| s.flex_col().width_full()),
    )
    .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full());
    v_stack((title, sprite::view(ui, busy), quick, head, none, list))
        .style(move |s| s.size_full().cursor(CursorStyle::Default).color(t.get().side_fg))
}

/// The driver's word on its own quick task, taken away from the parts after it; the rest is left to them.
pub(super) fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "agent_task_new" if m["key"].as_str() == Some(format!("pet:{}", ASKED.with(Cell::get)).as_str()) => {
            heard(ui, m);
            // Begun: listed now, and followed while it is at work (the driver says when it waits and when it ends).
            if m["id"].is_string() {
                send(json!({"type": "jobs"}));
            }
            true
        }
        // An earlier quick task's late word, or another face's: not this one's.
        "agent_task_new" => m["key"].as_str().is_some_and(|k| k.starts_with("pet:")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_quick_task_is_the_tasks_views_message_with_its_own_key_and_its_word_is_its_own() {
        assert_eq!(
            quick_task("  Find the TODOs  ", true, 3),
            Some(json!({"type": "agent_task_new", "prompt": "Find the TODOs", "edits": true, "key": "pet:3"}))
        );
        assert_eq!(quick_task("   ", false, 4), None, "nothing to do: nothing sent");
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        ASKED.with(|a| a.set(3));
        let p = ui.state::<Pet>();
        p.busy.set(true);
        p.prompt.set("Find the TODOs".into());
        // The Tasks view's own start, and another face's: left to the Tasks view.
        assert!(!take(ui, &json!({"type": "agent_task_new", "id": "yours-1", "text": "x started."}), &send));
        assert!(p.busy.get_untracked());
        // A refusal (plan mode, one such task at a time): said as the driver said it, the words kept.
        let refused = "A task of yours that may change files is at work already: one such task runs at a time.";
        assert!(take(ui, &json!({"type": "agent_task_new", "error": refused, "key": "pet:3"}), &send));
        assert_eq!(p.said.get_untracked(), Some((true, refused.to_string())));
        assert!(!p.busy.get_untracked());
        assert_eq!(p.prompt.get_untracked(), "Find the TODOs");
        // Started: said, and the words go. A late word of an earlier one is not taken for it.
        p.busy.set(true);
        assert!(take(ui, &json!({"type": "agent_task_new", "error": "late", "key": "pet:2"}), &send));
        assert!(p.busy.get_untracked());
        assert!(take(
            ui,
            &json!({"type": "agent_task_new", "id": "yours-2", "text": "Find the TODOs started.", "key": "pet:3"}),
            &send
        ));
        assert_eq!(p.said.get_untracked(), Some((false, "Find the TODOs started.".to_string())));
        assert_eq!(p.prompt.get_untracked(), "");
        assert_eq!(*asked.borrow(), vec![json!({"type": "jobs"})], "the jobs asked for once it began, not before");
    }

    #[test]
    fn it_shows_the_jobs_at_work_and_answers_only_the_ones_that_wait_on_a_question_of_theirs() {
        let m = json!({"items": [
            {"id": "loop:2", "kind": "loop", "title": "Tidy", "state": "waiting", "question": "Run `rm -r out`?", "ask": 7},
            {"id": "shell:1", "kind": "shell", "title": "npm run dev", "state": "running"},
            {"id": "schedule:n/1", "kind": "schedule", "title": "nightly", "state": "completed"},
            {"id": "arena:r1", "kind": "arena", "title": "Triage", "state": "waiting", "question": "Approve?"},
        ]});
        let shown = at_work(&crate::jobs::listed(&m));
        assert_eq!(shown.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["loop:2", "shell:1", "arena:r1"]);
        assert!(under_question(&shown[0]).1.is_some());
        assert!(under_question(&shown[2]).1.is_none(), "Arena's question is Arena's");
        // Allow once is that one call: no more is sent than its number (no "always", no mode).
        let (yes, no) = under_question(&shown[0]).1.expect("answers");
        assert_eq!(yes.as_object().map(|o| o.len()), Some(4));
        assert_eq!((yes["answer"].as_str(), no["answer"].as_str()), (Some("yes"), Some("no")));
        assert_eq!(crate::automation::state_line(&shown[1], 0).split(" \u{b7} ").next(), Some("Command"));
    }

    #[test]
    fn a_waiting_job_shows_what_its_call_was_asked_with_beside_its_answers() {
        let m = json!({"items": [
            {"id": "sub-agent:s/yours-1", "kind": "sub-agent", "title": "Fix it", "state": "waiting",
             "question": "Allow edit_file to change this file? src/main.rs", "ask": 3,
             "arguments": {"path": "src/main.rs", "content": "fn main() {}\n"}},
            {"id": "shell:1", "kind": "shell", "title": "make", "state": "running", "arguments": {"command": "make"}},
        ]});
        let all = crate::jobs::listed(&m);
        let (asked, answers) = under_question(&all[0]);
        let asked = asked.expect("what Allow once lets run");
        assert!(asked.contains("src/main.rs") && asked.contains("fn main() {}"), "{asked}");
        assert!(answers.is_some(), "beside Allow once and Deny");
        assert_eq!(under_question(&all[1]), (None, None), "at work, it waits on nothing");
        // Asked again with other arguments: its row is drawn again.
        let other = Job { arguments: json!({"path": "src/lib.rs", "content": "pub fn f() {}\n"}), ..all[0].clone() };
        assert_ne!(row_key(&all[0]), row_key(&other));
    }

    #[test]
    fn a_job_opened_from_the_pet_is_a_run_s_row_or_the_driver_s_job_open() {
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        ui.state::<Pet>().hidden.set(true);
        let job =
            |id: &str, kind: &str| Job { id: id.into(), kind: kind.into(), state: "waiting".into(), ..Job::default() };
        // An Arena run: its row of Runs, opened (its steps read), the main window no longer said hidden.
        open_job(ui, &send, &job("arena:r1", "arena"));
        assert_eq!(*asked.borrow(), vec![json!({"type": "arena_agent_run_get", "run": "r1"})]);
        assert!(!ui.state::<Pet>().hidden.get_untracked(), "the main window shown");
        // A background task: the driver opens it in the Tasks view.
        asked.borrow_mut().clear();
        open_job(ui, &send, &job("sub-agent:s/yours-1", "sub-agent"));
        assert_eq!(*asked.borrow(), vec![json!({"type": "job_open", "id": "sub-agent:s/yours-1"})]);
    }
}
