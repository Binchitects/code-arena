//! What the PET's window shows (`pet.rs` holds the window itself): its title, the character, what waits for the person
//! (`card/asks.rs`), the jobs at work, the quick chat (`card/chat.rs`) and the task made of its words, with the driver's
//! word on it.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use floem::event::EventListener;
use floem::reactive::{SignalGet, SignalTrack, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, drag_window_area, dyn_stack, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::{Pet, close, show_main, sprite};
use crate::commands;
use crate::icons::icon;
use crate::jobs::{Job, Jobs};
use crate::state::{Send, Ui};
use crate::widgets::{By, action, caps, look, pressable_by};

mod asks;
mod chat;

/// The least height of the jobs and the talk while there are any: the questions above give way to it.
const TALK_LEAST: f64 = 96.0;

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
    let (p, chat) = (ui.state::<Pet>(), ui.state::<chat::Chat>());
    if p.busy.get_untracked() {
        return;
    }
    let n = ASKED.with(|a| a.get() + 1);
    let words = chat.task.get_untracked().unwrap_or_default();
    if let Some(m) = quick_task(&words, p.edits.get_untracked(), n) {
        ASKED.with(|a| a.set(n));
        p.busy.set(true);
        send(m);
    }
}

/// The driver's word on its last quick task: what it said, and whether it started (its words then go, from the box
/// too when they are still there).
fn heard(ui: Ui, m: &Value) {
    let (p, chat) = (ui.state::<Pet>(), ui.state::<chat::Chat>());
    p.busy.set(false);
    match (m["error"].as_str(), m["text"].as_str()) {
        (Some(e), _) => p.said.set(Some((true, e.to_string()))),
        (None, text) => {
            p.said.set(Some((false, text.unwrap_or("Started.").to_string())));
            let words = chat.task.get_untracked().unwrap_or_default();
            if p.prompt.with_untracked(|box_| box_.trim() == words) {
                p.prompt.set(String::new());
            }
            chat.task.set(None);
        }
    }
}

/// A button that only the pointer presses: what begins work or lets a call run is never a key's to do, which another
/// program could have sent. Where any program can send keys (X11) they do not even come to it.
fn by_pointer(ui: Ui, words: &'static str, primary: bool, on: impl Fn() + 'static) -> AnyView {
    if super::on_x11() {
        return super::face::pointed(ui, words, primary, || true, on);
    }
    button_at(ui, words, primary, false, on)
}

/// Whether a press counts on a button that `keys` may press or not.
fn pressed(keys: bool, by: By) -> bool {
    keys || by == By::Pointer
}

/// A button as a form's, that `keys` press too or not.
fn button_at(ui: Ui, words: &'static str, primary: bool, keys: bool, on: impl Fn() + 'static) -> AnyView {
    let t = ui.colors;
    pressable_by(label(move || words), move |by| {
        if pressed(keys, by) {
            on();
        }
    })
    .into_view()
    .style(move |s| {
        let c = t.get();
        let (bg, fg, hover) = if primary {
            (c.button_bg, c.button_fg, c.button_hover)
        } else {
            (c.button2_bg, c.button2_fg, c.button2_hover)
        };
        let s = s
            .height(look::H_LG)
            .items_center()
            .padding_horiz(look::PAD_BUTTON)
            .border_radius(look::R_MD)
            .font_size(look::TEXT)
            .background(bg)
            .color(fg)
            .selectable(false)
            .cursor(CursorStyle::Pointer)
            .hover(|s| s.background(hover));
        if primary { look::focus_ring_on_accent(s, &c) } else { look::focus_ring(s, &c) }
    })
    .into_any()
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

/// What a job's row is drawn from, so it is drawn again when any of it changes.
fn row_key(j: &Job) -> String {
    format!("{}|{}|{}", j.id, j.state, j.title)
}

/// A job's row: where it stands, and Open. What one waits on is said above, with its answers.
fn row(ui: Ui, send: Send, j: Job) -> AnyView {
    let t = ui.colors;
    let line = crate::automation::state_line(&j, now_ms());
    let title = j.title.clone();
    v_stack((
        h_stack((
            icon(crate::automation::state_icon(&j.state), 14.0).style(move |s| s.color(t.get().icon)),
            label(move || title.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
            action(t, "go-to-file", move || open_job(ui, &send, &j)),
        ))
        .style(|s| s.gap(6.0).items_center().width_full()),
        label(move || line.clone()).style(move |s| {
            s.font_size(12.0)
                .line_height(1.4)
                .padding_left(20.0)
                .min_width(0.0)
                .text_overflow(TextOverflow::Wrap)
                .color(t.get().desc)
        }),
    ))
    .style(move |s| {
        s.width_full().gap(2.0).padding_horiz(10.0).padding_vert(4.0).hover(|s| s.background(t.get().list_hover))
    })
    .into_any()
}

/// The PET's window: its title (dragged by), the character, what waits, then the jobs at work and the talk in one list,
/// and the box at its foot.
pub(super) fn view(ui: Ui, send: Send) -> impl IntoView {
    let (t, p, talk) = (ui.colors, ui.state::<Pet>(), ui.state::<chat::Chat>());
    let jobs = ui.state::<Jobs>().items;
    let busy = create_memo(move |_| jobs.with(|all| at_work(all)));
    let working = create_memo(move |_| busy.with(|all| all.iter().filter(|j| j.state != "waiting").cloned().collect()));
    let waits = asks::waiting(ui, busy);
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
    // The room is the question's, the talk's or the task's while there is one.
    let small = create_memo(move |_| {
        !waits.with(Vec::is_empty) || !talk.items.with(Vec::is_empty) || talk.task.with(Option::is_some)
    });
    let said = label(move || p.said.with(|s| s.as_ref().map(|(_, w)| w.clone()).unwrap_or_default())).style(move |s| {
        let c = t.get();
        let error = p.said.with(|s| s.as_ref().is_some_and(|(e, _)| *e));
        s.font_size(12.0)
            .padding_horiz(10.0)
            .padding_vert(4.0)
            .color(if error { c.error } else { c.desc })
            .apply_if(p.said.with(Option::is_none), |s| s.hide())
    });
    let head = label(move || format!("AT WORK ({})", working.with(Vec::<Job>::len)))
        .style(move |s| caps(s).padding_horiz(10.0).padding_vert(4.0).color(t.get().side_title))
        .style(move |s| s.apply_if(working.with(Vec::is_empty), |s| s.hide()));
    let row_send = send.clone();
    let list = dyn_stack(move || working.get(), row_key, move |j| row(ui, row_send.clone(), j))
        .style(|s| s.flex_col().width_full());
    // The last words are kept in view while an answer is written, once they are laid out.
    let tall = floem::reactive::create_rw_signal(0.0_f64);
    let middle = v_stack((head, list, chat::talk(ui, send.clone())))
        .on_resize(move |r| {
            if (tall.get_untracked() - r.height()).abs() >= 1.0 && talk.follows() {
                tall.set(r.height());
            }
        })
        .style(|s| s.width_full());
    let middle = scroll(middle)
        .scroll_to_percent(move || {
            tall.track();
            100.0
        })
        .style(move |s| {
            // An answer and the jobs keep some lines beside a question that waits. Not while a task is about to be
            // started: its words and its Start are what must be in sight then.
            let nothing = talk.items.with(Vec::is_empty) && working.with(Vec::is_empty);
            let least = if nothing || talk.task.with(Option::is_some) { 0.0 } else { TALK_LEAST };
            s.flex_grow(1.0_f32).flex_basis(0.0).min_height(least).width_full()
        });
    let begin = {
        let send = send.clone();
        move || start(ui, &send)
    };
    let body = v_stack((
        title,
        sprite::view(ui, small),
        asks::view(ui, send.clone(), waits),
        chat::due(ui, send.clone()),
        middle,
        said,
        chat::foot(ui, send.clone(), begin),
    ))
    .style(move |s| s.size_full().cursor(CursorStyle::Default).color(t.get().side_fg));
    // Moved, another button may be under the pointer than a moment ago.
    let body = body.on_event_cont(EventListener::WindowMoved, move |_| ui.state::<asks::Asks>().changed());
    chat::hears(ui, send, body.into_any())
}

/// Whether a reminder came due that the person has not said they saw.
pub(super) fn reminds(ui: Ui) -> bool {
    ui.state::<chat::Chat>().reminders.with_untracked(|r| !r.is_empty())
}

/// The driver's word on its own quick task, taken away from the parts after it; the rest is left to them.
pub(super) fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    // The questions are every part's to hear.
    asks::take(ui, m);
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
        _ => chat::take(ui, m),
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
        let (p, chat) = (ui.state::<Pet>(), ui.state::<chat::Chat>());
        p.busy.set(true);
        p.prompt.set("Find the TODOs".into());
        chat.task.set(Some("Find the TODOs".into()));
        // The Tasks view's own start, and another face's: left to the Tasks view.
        assert!(!take(ui, &json!({"type": "agent_task_new", "id": "yours-1", "text": "x started."}), &send));
        assert!(p.busy.get_untracked());
        // A refusal (plan mode, one such task at a time): said as the driver said it, the words kept.
        let refused = "A task of yours that may change files is at work already: one such task runs at a time.";
        assert!(take(ui, &json!({"type": "agent_task_new", "error": refused, "key": "pet:3"}), &send));
        assert_eq!(p.said.get_untracked(), Some((true, refused.to_string())));
        assert!(!p.busy.get_untracked());
        assert_eq!(chat.task.get_untracked().as_deref(), Some("Find the TODOs"));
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
        assert_eq!((p.prompt.get_untracked().as_str(), chat.task.get_untracked()), ("", None));
        assert_eq!(*asked.borrow(), vec![json!({"type": "jobs"})], "the jobs asked for once it began, not before");
    }

    #[test]
    fn a_key_presses_no_button_that_is_the_pointer_s_alone() {
        // Allow once, Deny, Start and Tell the agent are made with `keys` false.
        assert!(pressed(false, By::Pointer) && !pressed(false, By::Keys));
        assert!(pressed(true, By::Keys) && pressed(true, By::Pointer));
    }

    #[test]
    fn return_in_the_box_only_asks_and_work_begins_with_the_words_shown_before_start() {
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let (p, chat) = (ui.state::<Pet>(), ui.state::<chat::Chat>());
        p.edits.set(true);
        p.prompt.set("  Delete the old files ".into());
        chat::ask(ui, &send);
        let sent = asked.borrow().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!((&sent[0]["type"], &sent[0]["text"]), (&json!("pet_ask"), &json!("Delete the old files")));
        // Nothing is about to be started: Start without words sends nothing.
        asked.borrow_mut().clear();
        start(ui, &send);
        assert!(asked.borrow().is_empty() && !p.busy.get_untracked());
        chat.task.set(Some("Delete the old files".into()));
        p.edits.set(false);
        start(ui, &send);
        start(ui, &send);
        assert_eq!(asked.borrow().len(), 1, "pressed twice, it begins once");
        assert_eq!(asked.borrow()[0]["edits"], false);
        assert_eq!(asked.borrow()[0]["prompt"], "Delete the old files");
    }

    #[test]
    fn it_shows_the_jobs_at_work_and_answers_only_the_ones_that_wait_on_a_question_of_theirs() {
        let ui = Ui::new();
        let m = json!({"items": [
            {"id": "loop:2", "kind": "loop", "title": "Tidy", "state": "waiting", "question": "Run `rm -r out`?", "ask": 7,
             "arguments": {"command": "rm -r out"}},
            {"id": "shell:1", "kind": "shell", "title": "npm run dev", "state": "running"},
            {"id": "schedule:n/1", "kind": "schedule", "title": "nightly", "state": "completed"},
            {"id": "arena:r1", "kind": "arena", "title": "Triage", "state": "waiting", "question": "Approve?"},
        ]});
        let shown = at_work(&crate::jobs::listed(&m));
        assert_eq!(shown.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["loop:2", "shell:1", "arena:r1"]);
        let waits = asks::waiting(ui, create_memo(move |_| shown.clone())).get_untracked();
        assert_eq!(waits.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["Tidy", "Triage"]);
        // Allow once is that one call: no more is sent than its number (no "always", no mode).
        let (yes, no) = waits[0].offered(true).expect("answers");
        assert_eq!(yes.as_object().map(|o| o.len()), Some(4));
        assert_eq!((yes["answer"].as_str(), no["answer"].as_str()), (Some("yes"), Some("no")));
        assert_eq!(waits[0].shown.lines, ["command: rm -r out"]);
        assert!(waits[1].offered(true).is_none(), "Arena's question is Arena's");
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
