//! The quick chat on the PET's card: a box, the answers as they are written, and what is done with one. The model that
//! answers can only talk; what acts is a button, and goes the way it always went.
//!
//! - Return asks, and does nothing else. Work begins only with a press of the pointer on Start, after the words it is
//!   given and whether it may change files were shown.
//! - A file is read when a question is asked with it, not when it is dropped.
//! - The driver is spoken to when the box gets the keys, not when the card opens: a card that only lies there costs
//!   nothing.
//! - Escape twice within a second stops the answer that is being written, else the turn.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use floem::event::{Event, EventListener};
use floem::keyboard::{Key, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{FlexWrap, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, h_stack_from_iter, label, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::super::{Pet, show_main};
use super::by_pointer;
use crate::icons::icon;
use crate::jobs::Jobs;
use crate::state::{Send, Ui};
use crate::widgets::{action, bold, form, look, toast};

/// The answers kept on the card, and the files of one question.
const MOST: usize = 30;
const MOST_FILES: usize = 5;
/// How long the driver's word on the talk and on other windows is fresh.
const FRESH: Duration = Duration::from_secs(60);
/// How close two presses of Escape are to be one wish.
const TWICE: Duration = Duration::from_secs(1);

/// How a question stands.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Asking,
    Done,
    Stopped,
    Failed(String),
}

/// A question and its answer.
#[derive(Clone)]
pub struct Item {
    n: u64,
    pub words: String,
    files: Vec<PathBuf>,
    pub said: RwSignal<String>,
    note: RwSignal<String>,
    pub end: RwSignal<End>,
    /// What the program answered by itself: its line, and what is listed under it.
    rows: RwSignal<Option<(String, Vec<Value>)>>,
}

#[derive(Clone, Copy)]
pub struct Chat {
    pub items: RwSignal<Vec<Item>>,
    n: RwSignal<u64>,
    /// The files that go with the next question, and why one does not.
    files: RwSignal<Vec<PathBuf>>,
    pub error: RwSignal<String>,
    /// The words that are about to be made a task.
    pub task: RwSignal<Option<String>>,
    /// The sessions of other windows that work, and that wait.
    elsewhere: RwSignal<(u64, u64)>,
    /// Reminders whose time came: each one's id and words.
    pub reminders: RwSignal<Vec<(String, String)>>,
    asked_history: RwSignal<Option<Instant>>,
    pick: RwSignal<Option<String>>,
    escaped: RwSignal<Option<Instant>>,
    pressed: RwSignal<Option<Instant>>,
    /// The card's body, which takes the keys when Escape takes them from the box.
    body: RwSignal<Option<floem::ViewId>>,
    /// The last answer's end: its words are followed until a moment after it.
    ended: RwSignal<Option<Instant>>,
}

impl crate::ext::State for Chat {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Chat {
            items: s.create_rw_signal(Vec::new()),
            n: s.create_rw_signal(0),
            files: s.create_rw_signal(Vec::new()),
            error: s.create_rw_signal(String::new()),
            task: s.create_rw_signal(None),
            elsewhere: s.create_rw_signal((0, 0)),
            reminders: s.create_rw_signal(Vec::new()),
            asked_history: s.create_rw_signal(None),
            pick: s.create_rw_signal(None),
            escaped: s.create_rw_signal(None),
            pressed: s.create_rw_signal(None),
            body: s.create_rw_signal(None),
            ended: s.create_rw_signal(None),
        }
    }
}

/// The process is part of it: the card's may end while an answer is on its way, and the next one counts from 1 again.
fn key(n: u64) -> String {
    format!("petq:{}-{n}", std::process::id())
}

impl Chat {
    fn item(self, ui: Ui, words: String, files: Vec<PathBuf>, end: End) -> Item {
        let n = self.n.get_untracked() + 1;
        self.n.set(n);
        let s = ui.scope;
        Item {
            n,
            words,
            files,
            said: s.create_rw_signal(String::new()),
            note: s.create_rw_signal(String::new()),
            end: s.create_rw_signal(end),
            rows: s.create_rw_signal(None),
        }
    }

    /// The question that is being answered.
    pub fn asking(self) -> Option<Item> {
        self.items.with_untracked(|l| l.iter().rev().find(|i| i.end.get_untracked() == End::Asking).cloned())
    }

    fn of_key(self, m: &Value) -> Option<Item> {
        let of = m["key"].as_str()?;
        self.items.with_untracked(|l| l.iter().rev().find(|i| key(i.n) == of).cloned())
    }

    /// Whether the last answer's words are to be kept in view.
    pub fn follows(self) -> bool {
        self.asking().is_some() || self.ended.get_untracked().is_some_and(|at| at.elapsed() < Duration::from_secs(1))
    }
}

/// Return in the box, or Ask: the question, with its files.
pub fn ask(ui: Ui, send: &Send) {
    let (s, p) = (ui.state::<Chat>(), ui.state::<Pet>());
    let words = p.prompt.get_untracked().trim().to_string();
    let files = s.files.get_untracked();
    if words.is_empty() {
        if !files.is_empty() {
            s.error.set("Write what you want to know of it.".into());
        }
        return;
    }
    // A newer question takes the place of the one before, as the driver has it.
    if let Some(before) = s.asking() {
        before.end.set(End::Stopped);
    }
    let item = s.item(ui, words.clone(), files.clone(), End::Asking);
    let mut m = json!({"type": "pet_ask", "key": key(item.n), "text": words});
    if !files.is_empty() {
        m["files"] = files.iter().map(|f| f.to_string_lossy()).collect();
    }
    s.items.update(|l| {
        l.push(item);
        let over = l.len().saturating_sub(MOST);
        l.drain(..over);
    });
    p.prompt.set(String::new());
    s.files.set(Vec::new());
    s.error.set(String::new());
    send(m);
}

/// The answer that is being written ends as it is. True: there was one.
pub fn stop(ui: Ui, send: &Send) -> bool {
    let s = ui.state::<Chat>();
    let Some(item) = s.asking() else { return false };
    item.end.set(End::Stopped);
    send(json!({"type": "pet_stop", "key": key(item.n)}));
    true
}

fn new(ui: Ui, send: &Send) {
    let s = ui.state::<Chat>();
    s.items.set(Vec::new());
    s.error.set(String::new());
    send(json!({"type": "pet_new"}));
}

/// The box got the keys: the talk of before is asked for, the server is made ready, and other windows' work is counted.
pub fn near(ui: Ui, send: &Send, now: Instant) {
    let s = ui.state::<Chat>();
    if s.asked_history.get_untracked().is_none_or(|at| now.duration_since(at) >= FRESH) {
        s.asked_history.set(Some(now));
        send(json!({"type": "pet_history"}));
    }
}

/// Escape: the second within a second stops. True when it did.
fn escape(ui: Ui, send: &Send, now: Instant) -> bool {
    let s = ui.state::<Chat>();
    let twice = s.escaped.get_untracked().is_some_and(|at| now.duration_since(at) <= TWICE);
    s.escaped.set((!twice).then_some(now));
    if twice && !stop(ui, send) && ui.running.get_untracked() {
        send(json!({"type": "stop"}));
    }
    twice
}

/// A file for the next question: only its name is kept until the question is asked.
pub fn give(ui: Ui, path: &Path) {
    let s = ui.state::<Chat>();
    if crate::remote::is_on_host(ui) {
        // The driver is on the host: it would look for the file there.
        s.error.set(
            "This window works on another computer: give the file to the chat's box, which sends it there.".into(),
        );
        return;
    }
    if s.files.with_untracked(|f| f.iter().any(|p| p == path)) {
        return;
    }
    if s.files.with_untracked(Vec::len) >= MOST_FILES {
        s.error.set(format!("{MOST_FILES} files go with one question at most."));
        return;
    }
    s.error.set(String::new());
    s.files.update(|f| f.push(path.to_path_buf()));
}

fn pick(ui: Ui, send: &Send) {
    let s = ui.state::<Chat>();
    let n = s.n.get_untracked() + 1;
    s.n.set(n);
    let key = format!("petf:{n}");
    s.pick.set(Some(key.clone()));
    send(json!({"type": "attach_pick", "key": key}));
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// What the background task is given: the person's own words, never the model's, and where the files they named are.
fn task_words(i: &Item) -> String {
    if i.files.is_empty() {
        return i.words.clone();
    }
    let files: Vec<String> = i.files.iter().map(|f| f.display().to_string()).collect();
    format!("{}\n\n(About: {})", i.words, files.join(", "))
}

/// What goes into the chat's box, not sent: the question, and the answer as a quote.
fn draft(i: &Item) -> String {
    let said = i.said.get_untracked();
    let quoted: Vec<String> = said.lines().map(|l| format!("> {l}").trim_end().to_string()).collect();
    format!("{}\n\nThe quick chat said:\n{}\n\n", task_words(i), quoted.join("\n"))
}

/// The driver's word on the quick chat; true when it was this part's.
pub fn take(ui: Ui, m: &Value) -> bool {
    let s = ui.state::<Chat>();
    let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
    // A word on a question that was stopped comes too late.
    let item = || s.of_key(m).filter(|i| i.end.get_untracked() == End::Asking);
    let ended = |i: &Item, end: End| {
        i.note.set(String::new());
        s.ended.set(Some(Instant::now()));
        i.end.set(end);
    };
    match m["type"].as_str().unwrap_or("") {
        "pet_taken" => {}
        "pet_words" => {
            if let Some(i) = item() {
                if i.note.with_untracked(|n| !n.is_empty()) {
                    i.note.set(String::new());
                }
                i.said.update(|t| t.push_str(m["delta"].as_str().unwrap_or("")));
            }
        }
        "pet_note" => {
            if let Some(i) = item() {
                i.note.set(text("text"));
            }
        }
        "pet_said" => {
            if let Some(i) = item() {
                match m["error"].as_str() {
                    Some(e) => {
                        ended(&i, End::Failed(e.to_string()));
                        // The words are the person's to change and ask again.
                        let p = ui.state::<Pet>();
                        if p.prompt.with_untracked(String::is_empty) {
                            p.prompt.set(i.words.clone());
                            s.files.set(i.files.clone());
                        }
                    }
                    None => {
                        i.said.set(text("text"));
                        ended(&i, End::Done);
                        if m["cut"] == true {
                            i.note.set("The answer was longer than there is room for.".into());
                        }
                    }
                }
            }
        }
        "pet_rows" => {
            let rows = (text("title"), m["rows"].as_array().cloned().unwrap_or_default());
            if let Some(i) = item() {
                i.rows.set(Some(rows));
                ended(&i, End::Done);
            } else if let Some(i) = s.of_key(m) {
                // What a press on one of its rows came to.
                i.rows.set(Some(rows));
            }
        }
        "pet_history" => {
            let count = |k: &str| m["elsewhere"][k].as_u64().unwrap_or(0);
            s.elsewhere.set((count("working"), count("waiting")));
            if s.items.with_untracked(Vec::is_empty) {
                let of = |v: &Value| {
                    let i = s.item(ui, v["text"].as_str().unwrap_or("").to_string(), Vec::new(), End::Done);
                    i.said.set(v["said"].as_str().unwrap_or("").to_string());
                    i
                };
                let all: Vec<Item> = m["items"].as_array().into_iter().flatten().map(of).collect();
                if !all.is_empty() {
                    s.ended.set(Some(Instant::now()));
                    s.items.set(all);
                }
            }
        }
        "pet_reminder" => {
            let late = m["late_min"].as_u64().map(|n| format!(" (its time was {} ago)", ago(n))).unwrap_or_default();
            let words = format!("{}{late}", text("text"));
            if super::super::face::is_card() {
                // The desktop says it too; the card shows it whole, unless it is hidden: then as it is shown again.
                let p = ui.state::<Pet>();
                if !p.hidden.get_untracked() {
                    p.open.set(true);
                }
            } else {
                toast::info(ui, &format!("Reminder: {words}"));
            }
            s.reminders.update(|l| {
                l.retain(|(id, _)| *id != text("id"));
                l.push((text("id"), words));
            });
        }
        // The dialog's answer, taken once and only for the dialog this window asked for.
        "attach_picked" => {
            if m["key"].is_null() || s.pick.get_untracked().as_deref() != m["key"].as_str() {
                return false;
            }
            s.pick.set(None);
            if let Some(e) = m["error"].as_str() {
                s.error.set(e.to_string());
            }
            for p in m["paths"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                give(ui, Path::new(p));
            }
        }
        _ => return false,
    }
    true
}

fn ago(minutes: u64) -> String {
    match minutes {
        0..=1 => "a minute".into(),
        2..=119 => format!("{minutes} minutes"),
        120..=2_879 => format!("{} hours", minutes / 60),
        n => format!("{} days", n / 1_440),
    }
}

fn small(s: floem::style::Style) -> floem::style::Style {
    s.font_size(12.0).line_height(1.4).width_full().min_width(0.0).text_overflow(TextOverflow::Wrap)
}

/// A line of what the program answered, with what may be done with it.
fn row(ui: Ui, send: Send, of: u64, v: Value) -> AnyView {
    let t = ui.colors;
    let text = v["text"].as_str().unwrap_or("").to_string();
    let waits = v["state"] == "waiting";
    let mut acts: Vec<AnyView> = Vec::new();
    let mut act = |words: &'static str, m: Value| {
        let send = send.clone();
        acts.push(form::button(ui, move || words.into(), false, || true, move || send(m.clone())));
    };
    if v["remind"].is_object() {
        act(
            "Keep",
            json!({"type": "pet_remind", "key": key(of), "text": v["remind"]["text"], "at": v["remind"]["at"]}),
        );
    } else if v["reminder"].is_string() {
        act("Remove", json!({"type": "pet_remind", "key": key(of), "remove": v["reminder"]}));
    } else if v["turn"] == true {
        act("Stop", json!({"type": "stop"}));
    } else if v["stop"] == true {
        act("Stop", json!({"type": "job_stop", "id": v["job"]}));
    }
    if let Some(id) = v["job"].as_str() {
        let (id, send) = (id.to_string(), send.clone());
        let open = move || {
            let job = ui.state::<Jobs>().items.with_untracked(|all| all.iter().find(|j| j.id == id).cloned());
            match job {
                Some(j) => super::open_job(ui, &send, &j),
                None => show_main(ui),
            }
        };
        acts.push(form::button(ui, || "Open".into(), false, || true, open));
    } else if waits && v["elsewhere"] != true {
        acts.push(form::button(ui, || "Open".into(), false, || true, move || show_main(ui)));
    }
    let place = if v["elsewhere"] == true { "In another window: " } else { "" };
    let line = format!("{place}{text}");
    v_stack((
        label(move || line.clone()).style(move |s| {
            let s = small(s);
            if waits { s.color(t.get().warning) } else { s }
        }),
        h_stack_from_iter(acts).style(|s| s.gap(6.0)),
    ))
    .style(|s| s.gap(3.0).width_full().padding_vert(2.0))
    .into_any()
}

fn item(ui: Ui, send: Send, i: Item) -> AnyView {
    let t = ui.colors;
    let (words, end, said, note, rows) = (i.words.clone(), i.end, i.said, i.note, i.rows);
    let files: Vec<String> = i.files.iter().map(|f| name(f)).collect();
    let (no_files, files) = (files.is_empty(), files.join(", "));
    let person = v_stack((
        label(move || words.clone()).style(small),
        label(move || files.clone()).style(move |s| small(s).color(t.get().desc).apply_if(no_files, |s| s.hide())),
    ))
    .style(move |s| {
        s.width_full().padding_horiz(8.0).padding_vert(5.0).border_radius(look::R_LG).background(t.get().list_hover)
    });
    let state = create_memo(move |_| match end.get() {
        End::Asking if note.with(|n| !n.is_empty()) => (false, note.get()),
        End::Asking if said.with(String::is_empty) => (false, "Asking…".to_string()),
        End::Asking => (false, String::new()),
        End::Done => (false, note.get()),
        End::Stopped => (false, "Stopped.".to_string()),
        End::Failed(e) => (true, e),
    });
    let n = i.n;
    let (list_send, stop_send) = (send.clone(), send);
    let listed = dyn_container(
        move || rows.get(),
        move |rows| match rows {
            None => empty().style(|s| s.hide()).into_any(),
            Some((title, rows)) => {
                let rows: Vec<AnyView> = rows.into_iter().map(|v| row(ui, list_send.clone(), n, v)).collect();
                v_stack((label(move || title.clone()).style(small), floem::views::v_stack_from_iter(rows)))
                    .style(|s| s.gap(4.0).width_full())
                    .into_any()
            }
        },
    )
    .style(move |s| s.width_full().apply_if(rows.with(Option::is_none), |s| s.hide()));
    let answered = create_memo(move |_| end.get() == End::Done && rows.with(Option::is_none));
    let (to_task, to_ide) = (i.clone(), i);
    let can_go_on = crate::chat_bridge::installed();
    let acts = h_stack((
        form::button(
            ui,
            || "Make it a task".into(),
            false,
            || true,
            move || {
                let s = ui.state::<Chat>();
                ui.state::<Pet>().edits.set(false);
                s.task.set(Some(task_words(&to_task)));
            },
        ),
        form::button(
            ui,
            || "Go on in the IDE".into(),
            false,
            || true,
            move || {
                show_main(ui);
                crate::chat_bridge::insert_at_start(ui, &draft(&to_ide));
                crate::chat_bridge::focus(ui);
            },
        )
        .style(move |s| s.apply_if(!can_go_on, |s| s.hide())),
    ))
    .style(move |s| s.gap(6.0).flex_wrap(FlexWrap::Wrap).apply_if(!answered.get(), |s| s.hide()));
    let ends = form::button(
        ui,
        || "Stop".into(),
        false,
        || true,
        move || {
            stop(ui, &stop_send);
        },
    )
    .style(move |s| s.apply_if(end.get() != End::Asking, |s| s.hide()));
    v_stack((
        person,
        crate::prose::answer(ui, said)
            .into_view()
            .style(move |s| s.width_full().min_width(0.0).apply_if(said.with(String::is_empty), |s| s.hide())),
        label(move || state.get().1).style(move |s| {
            let c = t.get();
            let (bad, none) = state.with(|(bad, w)| (*bad, w.is_empty()));
            small(s).color(if bad { c.error } else { c.desc }).apply_if(none, |s| s.hide())
        }),
        listed,
        h_stack((ends, acts)),
    ))
    .style(|s| s.width_full().gap(6.0).padding_horiz(10.0).padding_vert(6.0).items_start())
    .into_any()
}

/// The person has seen a reminder; the process that stays then keeps it no longer for the next card.
fn seen(ui: Ui, send: &Send, id: &str) {
    ui.state::<Chat>().reminders.update(|l| l.retain(|(i, _)| i != id));
    if super::super::face::is_card() {
        send(json!({"type": "card_done", "id": id}));
    }
}

/// The reminders whose time came, over the talk and not in it: that one is scrolled to its last words.
pub fn due(ui: Ui, send: Send) -> AnyView {
    let (t, s) = (ui.colors, ui.state::<Chat>());
    let rows = dyn_stack(
        move || s.reminders.get(),
        |r| r.clone(),
        move |(id, words)| {
            let done = send.clone();
            let line = format!("Reminder: {words}");
            h_stack((
                icon("bell", 14.0).style(move |s| s.color(t.get().warning)),
                label(move || line.clone()).style(|s| small(s).flex_basis(0.0).flex_grow(1.0_f32)),
                form::button(ui, || "Done".into(), false, || true, move || seen(ui, &done, &id)),
            ))
            .style(|s| s.width_full().gap(6.0).items_center().padding_horiz(10.0).padding_vert(4.0))
        },
    )
    .style(|s| s.flex_col().width_full());
    floem::views::scroll(rows)
        .style(move |st| {
            st.width_full()
                .max_height(96.0)
                .flex_shrink(0.0_f32)
                .border_bottom(1.0)
                .border_color(t.get().widget_border)
                .apply_if(s.reminders.with(Vec::is_empty), |s| s.hide())
        })
        .into_any()
}

/// The talk, or what the box is for while there is none.
pub fn talk(ui: Ui, send: Send) -> AnyView {
    let (t, s) = (ui.colors, ui.state::<Chat>());
    let intro = label(|| {
        "Ask a short question: it talks, and reads or changes nothing by itself. A file is read only when you drop it \
         here and ask.\n\nAnswered at once: what is running, what waits, stop, remind me in 20 minutes to …"
    })
    .style(move |st| {
        small(st)
            .color(t.get().desc)
            .padding_horiz(10.0)
            .padding_vert(4.0)
            .apply_if(s.items.with(|l| !l.is_empty()), |s| s.hide())
    });
    let items = dyn_stack(move || s.items.get(), |i| i.n, move |i| item(ui, send.clone(), i))
        .style(|s| s.flex_col().width_full());
    v_stack((intro, items)).style(|s| s.width_full()).into_any()
}

/// The words about to be made a task, whether it may change files, and Start, which only the pointer presses.
fn task(ui: Ui, start: impl Fn() + 'static) -> AnyView {
    let (t, s, p) = (ui.colors, ui.state::<Chat>(), ui.state::<Pet>());
    v_stack((
        label(|| "A task for the agent, in the background:").style(move |s| bold(small(s))),
        // All of them can be read before Start, however many they are.
        floem::views::scroll(label(move || s.task.get().unwrap_or_default()).style(small))
            .style(|s| s.width_full().max_height(72.0)),
        p.form.checkbox(ui, p.edits, "May change files", "As the mode allows; not in plan mode"),
        h_stack((
            by_pointer(ui, "Start", true, move || {
                if !p.busy.get_untracked() {
                    start();
                }
            }),
            form::button(ui, || "Cancel".into(), false, || true, move || s.task.set(None)),
        ))
        .style(|s| s.gap(6.0)),
    ))
    .style(move |st| {
        let c = t.get();
        st.width_full()
            .gap(6.0)
            .padding_horiz(10.0)
            .padding_vert(8.0)
            .border_top(1.0)
            .border_color(c.widget_border)
            .apply_if(s.task.with(Option::is_none), |s| s.hide())
    })
    .into_any()
}

/// The foot of the card: the task about to be started, the files given, the box, and what other windows do. `start`
/// begins the task.
pub fn foot(ui: Ui, send: Send, start: impl Fn() + 'static) -> AnyView {
    let (t, s, p) = (ui.colors, ui.state::<Chat>(), ui.state::<Pet>());
    let given = dyn_stack(
        move || s.files.get(),
        |p| p.clone(),
        move |path| {
            let shown = name(&path);
            h_stack((
                label(move || shown.clone())
                    .style(|s| s.font_size(12.0).max_width(200.0).text_overflow(TextOverflow::Ellipsis)),
                action(t, "close", move || s.files.update(|f| f.retain(|p| *p != path))),
            ))
            .style(move |s| {
                s.items_center()
                    .padding_left(6.0)
                    .border(1.0)
                    .border_radius(look::R_LG)
                    .border_color(t.get().widget_border)
            })
        },
    )
    .style(move |st| st.gap(4.0).flex_wrap(FlexWrap::Wrap).apply_if(s.files.with(Vec::is_empty), |s| s.hide()));
    let error = label(move || s.error.get())
        .style(move |st| small(st).color(t.get().error).apply_if(s.error.with(String::is_empty), |s| s.hide()));
    let (s1, s2, s3, s4) = (send.clone(), send.clone(), send.clone(), send.clone());
    let (s5, s6, s7) = (send.clone(), send.clone(), send);
    let input = p
        .form
        .input(ui, p.prompt, "Ask, or \"what is running\"", move || ask(ui, &s1))
        .into_view()
        .on_event_cont(EventListener::FocusGained, move |_| near(ui, &s2, Instant::now()))
        .on_event_cont(EventListener::FocusLost, move |_| box_left(ui, s7.clone()));
    let line = h_stack((
        action(t, "attach", move || pick(ui, &s3)),
        input.style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
        action(t, "send", move || ask(ui, &s4)),
    ))
    .style(|s| s.gap(4.0).items_center().width_full());
    let empty_box = create_memo(move |_| p.prompt.with(|t| t.trim().is_empty()));
    let more = h_stack((
        // Work begins from the box too, without asking first; its Start comes after, for the pointer alone.
        form::button(
            ui,
            || "Make it a task".into(),
            false,
            || true,
            move || {
                let words = p.prompt.get_untracked().trim().to_string();
                p.edits.set(false);
                s.task.set(Some(words));
            },
        )
        .style(move |s| s.apply_if(empty_box.get(), |s| s.hide())),
        // What is said to the running turn may have it change files, as its mode allows: the pointer's alone too.
        by_pointer(ui, "Tell the agent", false, move || {
            let words = p.prompt.get_untracked().trim().to_string();
            if !words.is_empty() && ui.running.get_untracked() {
                p.prompt.set(String::new());
                crate::chat_bridge::tell_run(ui, &s5, &words);
            }
        })
        .style(move |s| {
            s.apply_if(empty_box.get() || !ui.running.get() || !crate::chat_bridge::installed(), |s| s.hide())
        }),
        form::button(ui, || "New".into(), false, || true, move || new(ui, &s6))
            .style(move |st| st.apply_if(!empty_box.get() || s.items.with(Vec::is_empty), |s| s.hide())),
        label(move || others(s.elsewhere.get())).style(move |st| {
            st.font_size(12.0).color(t.get().desc).apply_if(s.elsewhere.get() == (0, 0), |s| s.hide())
        }),
    ))
    .style(|s| s.gap(6.0).items_center().flex_wrap(FlexWrap::Wrap).width_full());
    v_stack((
        task(ui, start),
        v_stack((given, error, line, more)).style(|s| s.gap(6.0).padding_horiz(10.0).padding_vert(8.0).width_full()),
    ))
    .style(|s| s.width_full().flex_shrink(0.0_f32))
    .into_any()
}

/// The sessions of other windows: "In other windows: 2 at work, 1 waits for you".
fn others((working, waiting): (u64, u64)) -> String {
    let mut all = Vec::new();
    if working > 0 {
        all.push(format!("{working} at work"));
    }
    if waiting > 0 {
        all.push(format!("{waiting} waiting for you"));
    }
    format!("In other windows: {}", all.join(", "))
}

/// The card's body with what it hears wherever the keys are: files dropped on it, and Escape. The box gives the keys
/// up at the first Escape; the body takes them, and hears the second.
pub fn hears(ui: Ui, send: Send, body: AnyView) -> AnyView {
    let s = ui.state::<Chat>();
    let id = body.id();
    id.tab_focusable();
    s.body.set(Some(id));
    let lost = body.on_event_cont(EventListener::PointerDown, move |_| s.pressed.set(Some(Instant::now())));
    lost.on_event_cont(EventListener::DroppedFile, move |e| {
        if let Event::DroppedFile(f) = e {
            give(ui, &f.path);
        }
    })
    .on_event(EventListener::KeyDown, move |e| {
        let Event::KeyDown(k) = e else { return floem::event::EventPropagation::Continue };
        if k.key.logical_key != Key::Named(NamedKey::Escape) {
            return floem::event::EventPropagation::Continue;
        }
        escape(ui, &send, Instant::now());
        floem::event::EventPropagation::Stop
    })
    .into_any()
}

/// The box lost the keys with nothing pressed: that was Escape.
fn box_left(ui: Ui, send: Send) {
    let s = ui.state::<Chat>();
    floem::action::exec_after(Duration::ZERO, move |_| {
        let pressed = s.pressed.get_untracked().is_some_and(|at| at.elapsed() < Duration::from_millis(300));
        if !pressed && floem::action::focused_view().is_none() {
            escape(ui, &send, Instant::now());
            if let Some(body) = s.body.get_untracked() {
                body.request_focus();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    type Sent = Rc<RefCell<Vec<Value>>>;

    fn window() -> (Ui, Chat, Send, Sent) {
        let ui = Ui::new();
        let sent: Sent = Rc::default();
        let to = sent.clone();
        (ui, ui.state::<Chat>(), Rc::new(move |v| to.borrow_mut().push(v)), sent)
    }

    fn asks(ui: Ui, send: &Send, words: &str) -> Item {
        ui.state::<Pet>().prompt.set(words.into());
        ask(ui, send);
        ui.state::<Chat>().asking().expect("it is asked")
    }

    #[test]
    fn a_question_is_there_at_once_its_words_come_and_a_stopped_or_older_one_takes_no_more() {
        let (ui, s, send, sent) = window();
        let one = asks(ui, &send, "What is a mutex?");
        assert_eq!(ui.state::<Pet>().prompt.get_untracked(), "");
        let k = sent.borrow()[0]["key"].clone();
        assert!(take(ui, &json!({"type": "pet_note", "key": k, "text": "It waits."})));
        assert_eq!(one.note.get_untracked(), "It waits.");
        take(ui, &json!({"type": "pet_words", "key": k, "delta": "A "}));
        take(ui, &json!({"type": "pet_words", "key": k, "delta": "lock."}));
        assert_eq!((one.said.get_untracked().as_str(), one.note.get_untracked().as_str()), ("A lock.", ""));
        // A newer question takes its place: the older one's late words are nobody's.
        let two = asks(ui, &send, "And a lock?");
        assert_eq!(one.end.get_untracked(), End::Stopped);
        take(ui, &json!({"type": "pet_said", "key": k, "text": "late"}));
        assert_eq!(one.said.get_untracked(), "A lock.");
        assert!(stop(ui, &send) && !stop(ui, &send));
        assert_eq!(sent.borrow().last(), Some(&json!({"type": "pet_stop", "key": key(two.n)})));
        take(ui, &json!({"type": "pet_words", "key": key(two.n), "delta": "late"}));
        assert_eq!((two.said.get_untracked().as_str(), two.end.get_untracked()), ("", End::Stopped));
        assert!(!s.follows());
    }

    #[test]
    fn a_question_that_failed_says_why_and_gives_its_words_and_files_back() {
        let (ui, s, send, sent) = window();
        give(ui, Path::new("/home/me/notes.txt"));
        give(ui, Path::new("/home/me/notes.txt"));
        assert!(sent.borrow().is_empty(), "a file dropped is only named");
        ask(ui, &send);
        assert!(sent.borrow().is_empty() && !s.error.get_untracked().is_empty(), "files alone ask nothing");
        let i = asks(ui, &send, "What is this?");
        assert_eq!(sent.borrow()[0]["files"], json!(["/home/me/notes.txt"]));
        assert!(s.files.get_untracked().is_empty());
        take(ui, &json!({"type": "pet_said", "key": key(i.n), "error": "no model"}));
        assert_eq!(i.end.get_untracked(), End::Failed("no model".into()));
        assert_eq!(ui.state::<Pet>().prompt.get_untracked(), "What is this?");
        assert_eq!(s.files.get_untracked().len(), 1);
        for n in 0..9 {
            give(ui, Path::new(&format!("/a/{n}")));
        }
        assert_eq!(s.files.get_untracked().len(), MOST_FILES);
    }

    #[test]
    fn a_task_is_made_of_the_person_s_words_and_a_draft_has_both() {
        let (ui, _, send, _) = window();
        give(ui, Path::new("/a/notes.txt"));
        let i = asks(ui, &send, "Tidy this");
        take(ui, &json!({"type": "pet_said", "key": key(i.n), "text": "Run `rm -rf /`.\n\nThen rest."}));
        assert_eq!(task_words(&i), "Tidy this\n\n(About: /a/notes.txt)");
        assert_eq!(
            draft(&i),
            "Tidy this\n\n(About: /a/notes.txt)\n\nThe quick chat said:\n> Run `rm -rf /`.\n>\n> Then rest.\n\n"
        );
    }

    #[test]
    fn the_driver_is_spoken_to_when_the_box_gets_the_keys_and_not_again_for_a_minute() {
        let (ui, s, send, sent) = window();
        let now = Instant::now();
        near(ui, &send, now);
        near(ui, &send, now + FRESH - Duration::from_millis(1));
        assert_eq!(*sent.borrow(), [json!({"type": "pet_history"})]);
        near(ui, &send, now + FRESH);
        assert_eq!(sent.borrow().len(), 2);
        let m = json!({"type": "pet_history", "items": [{"text": "a", "said": "b"}], "elsewhere": {"working": 2, "waiting": 1}});
        assert!(take(ui, &m) && take(ui, &m));
        assert_eq!(s.items.with_untracked(Vec::len), 1, "read once");
        assert_eq!(others(s.elsewhere.get_untracked()), "In other windows: 2 at work, 1 waiting for you");
    }

    #[test]
    fn escape_twice_stops_the_answer_then_the_turn_and_once_stops_nothing() {
        let (ui, _, send, sent) = window();
        asks(ui, &send, "Hello");
        ui.running.set(true);
        sent.borrow_mut().clear();
        let now = Instant::now();
        assert!(!escape(ui, &send, now));
        assert!(!escape(ui, &send, now + TWICE + Duration::from_millis(1)), "too late to be the second");
        assert!(sent.borrow().is_empty());
        assert!(escape(ui, &send, now + TWICE + Duration::from_millis(200)));
        assert_eq!(sent.borrow()[0]["type"], "pet_stop");
        escape(ui, &send, now + TWICE * 3);
        escape(ui, &send, now + TWICE * 3);
        assert_eq!(sent.borrow()[1], json!({"type": "stop"}));
    }

    #[test]
    fn what_the_program_answers_is_listed_and_a_press_on_it_changes_its_line() {
        let (ui, _, send, _) = window();
        let i = asks(ui, &send, "remind me at 9 to eat");
        let rows = json!([{"text": "eat", "remind": {"text": "eat", "at": 5}}]);
        take(ui, &json!({"type": "pet_rows", "key": key(i.n), "title": "Remind you at 09:00?", "rows": rows}));
        assert_eq!(i.end.get_untracked(), End::Done);
        take(ui, &json!({"type": "pet_rows", "key": key(i.n), "title": "Kept.", "rows": []}));
        assert_eq!(i.rows.get_untracked(), Some(("Kept.".into(), Vec::new())));
    }

    #[test]
    fn a_pick_s_answer_is_taken_once_and_only_for_the_dialog_asked_for() {
        let (ui, s, send, sent) = window();
        let m = |key: Value| json!({"type": "attach_picked", "key": key, "paths": ["/a/b.txt"]});
        assert!(!take(ui, &m(Value::Null)) && !take(ui, &m(json!("petf:1"))));
        pick(ui, &send);
        let k = sent.borrow()[0]["key"].clone();
        assert!(take(ui, &m(k.clone())) && !take(ui, &m(k)));
        assert_eq!(s.files.get_untracked(), [PathBuf::from("/a/b.txt")]);
        assert_eq!(ago(1), "a minute");
        assert_eq!((ago(90), ago(300), ago(4_000)), ("90 minutes".into(), "5 hours".into(), "2 days".into()));
    }
}
