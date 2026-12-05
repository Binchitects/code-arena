//! The Commands list, at the top of the Tasks view: the commands the agent ran in the thread as it is loaded (its
//! `run_shell` and `run_steps` calls), joined with the session's jobs (a command with no time limit or in the
//! background, `jobs_bar::Job`), those that run first, then the newest. A row says where it stands with an icon and
//! in words (a spinner, a check, a cross), its command, and "exit code 1 · 12.4s" (the exit code read from the
//! "Exit code N" its result begins with, a job's from the session's tasks); opened (a click, Enter or Space), its
//! output: the call's result, or a job's last 200 lines (`job_output`). Show in chat goes to its step in the thread,
//! opens its line and flashes it. Only commands are listed: the other calls are in the chat.
//!
//! It is reached from the terminal icon of a line of calls and of a command's card, from the chat header's Tasks
//! button (its badge counts the jobs running), and from the palette's Show Commands.

use std::collections::BTreeSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use floem::IntoView;
use floem::View as _;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use serde_json::{Value, json};

use super::calls::{self, State};
use super::jobs_bar::{self, Job};
use crate::icons::icon;
use crate::layout::View;
use crate::model::{Answer, Item, Kind, Tool};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, bold, caps};

/// Show Commands: the Tasks view, at its Commands list.
pub const SHOW: &str = "codeArena.chat.showCommands";

/// The list while the thread has run no command.
const NONE_YET: &str = "No commands run in this thread yet. Only commands are listed here: the other tool calls are in \
                        the chat.";

/// The exit code a command's result says it ended with: `run_shell` begins it with "Exit code N" (and ": signal"
/// when a signal ended it); none for one that said no code (stopped at its limit, ended by a signal).
pub fn exit_of(text: &str) -> Option<i64> {
    let rest = text.lines().next()?.strip_prefix("Exit code ")?;
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '-')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// The job a command became, as its result says it: "Job N runs with no time limit…", "Job N runs in the background
/// until stopped…", "Job N ended already, with exit code…".
pub fn job_of(text: &str) -> Option<u64> {
    let rest = text.strip_prefix("Job ")?;
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let id = rest[..end].parse().ok()?;
    (rest[end..].starts_with(" runs ") || rest[end..].starts_with(" ended ")).then_some(id)
}

/// A row of the list, by what it is: a call (its step's item id, its place in the step's calls), or a job whose call
/// is not in the thread loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    Call(u64, usize),
    Job(u64),
}

/// A command as its row says it.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub key: Key,
    pub command: String,
    pub state: State,
    pub exit: Option<i64>,
    /// How long it took (ms; 0: not said), and when one that runs began in this window.
    pub ms: u64,
    pub began: Option<Instant>,
    /// The job it became, as the session's tasks say it now.
    pub job: Option<Job>,
    /// Its result, and whether that was cut.
    pub text: String,
    pub cut: bool,
}

/// A job's state as a row's: running, ended with 0, ended otherwise, stopped.
fn job_state(j: &Job) -> State {
    match (j.status.as_str(), j.exit) {
        _ if j.running() => State::Running,
        ("stopped", _) => State::Interrupted,
        (_, Some(0)) => State::Done,
        _ => State::Failed,
    }
}

/// How long a job ran (to `now`, unix ms, while it runs).
fn job_ms(j: &Job, now: u64) -> u64 {
    j.ended_ms.unwrap_or(now).saturating_sub(j.started_ms)
}

/// The commands of the thread loaded (each step's `run_shell` and `run_steps` calls), with the jobs they became and
/// the jobs whose call is not loaded: those that run first, then the newest. `running`: whether the turn runs (a
/// call not ended in a turn that ended was interrupted).
pub fn commands(items: &[Item], jobs: &[Job], running: bool) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    for i in items {
        let Kind::Assistant(a) = &i.kind else { continue };
        a.tools.with(|ts| {
            for (n, t) in ts.iter().enumerate() {
                if !matches!(t.name.as_str(), "run_shell" | "run_steps") {
                    continue;
                }
                let job = if t.name == "run_shell" { job_of(&t.text) } else { None };
                let job = job.and_then(|id| jobs.iter().find(|j| j.id == id)).cloned();
                if let Some(j) = &job {
                    seen.insert(j.id);
                }
                let state = job.as_ref().map_or_else(|| calls::state(t, running), job_state);
                let exit = match &job {
                    Some(j) => j.exit,
                    None if t.name == "run_shell" => exit_of(&t.text),
                    None => None,
                };
                out.push(Command {
                    key: Key::Call(i.id, n),
                    command: command_of(t),
                    state,
                    exit,
                    ms: t.ms,
                    began: t.began.filter(|_| !t.done),
                    job,
                    text: t.text.clone(),
                    cut: t.cut,
                });
            }
        });
    }
    // Newest first, then those that run before the rest (a stable sort keeps the newest first among each).
    out.reverse();
    let mut others: Vec<Command> = jobs
        .iter()
        .rev()
        .filter(|j| !seen.contains(&j.id))
        .map(|j| Command {
            key: Key::Job(j.id),
            command: j.command.clone(),
            state: job_state(j),
            exit: j.exit,
            ms: 0,
            began: None,
            job: Some(j.clone()),
            text: String::new(),
            cut: false,
        })
        .collect();
    out.append(&mut others);
    out.sort_by_key(|c| c.state != State::Running);
    out
}

/// A command's words, its first line (a heredoc's lines are its output's, not the command's).
fn command_of(t: &Tool) -> String {
    let full = t.arguments["command"].as_str().map(str::to_string).unwrap_or_else(|| t.subject.clone());
    let mut lines = full.lines().map(str::trim_end).filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or_default().to_string();
    if lines.next().is_some() { first + " …" } else { first }
}

/// Where a row stands, in words: "running · 12s", "running, no time limit · 3m 12s", "exit code 1 · 12.4s", "not
/// allowed". `now`: unix ms, for a job's time.
pub fn words(c: &Command, now: u64) -> String {
    let took = match &c.job {
        Some(j) => calls::took(job_ms(j, now)),
        None if c.state == State::Running => c.began.map(|b| format!("{}s", b.elapsed().as_secs())).unwrap_or_default(),
        None if c.ms > 0 => calls::took(c.ms),
        None => String::new(),
    };
    let what = match (c.state, c.exit, &c.job) {
        (State::Running, _, Some(j)) => jobs_bar::standing(j),
        (State::Running, _, None) => "running".into(),
        (State::Waiting, ..) => "waiting for you".into(),
        (State::Denied, ..) => return "not allowed".into(),
        (State::Interrupted, _, Some(_)) => "stopped".into(),
        (State::Interrupted, ..) => return "interrupted".into(),
        (_, Some(code), _) => format!("exit code {code}"),
        (State::Failed, None, _) => "failed".into(),
        (State::Done, None, _) => "done".into(),
    };
    if took.is_empty() { what } else { format!("{what} \u{b7} {took}") }
}

/// The list's heading after "Commands": "3, 1 running".
pub fn heading(all: &[Command]) -> String {
    let running = all.iter().filter(|c| c.state == State::Running).count();
    if running > 0 { format!("{}, {running} running", all.len()) } else { all.len().to_string() }
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The list's own state: the rows opened, the one gone to, and the clock of those that run.
#[derive(Clone, Copy)]
struct Activity {
    open: RwSignal<BTreeSet<Key>>,
    focus: RwSignal<Option<(Key, u64)>>,
    tick: RwSignal<u64>,
    ticking: RwSignal<bool>,
}

impl crate::ext::State for Activity {
    fn new(ui: Ui) -> Activity {
        let s = ui.scope;
        Activity {
            open: s.create_rw_signal(BTreeSet::new()),
            focus: s.create_rw_signal(None),
            tick: s.create_rw_signal(0),
            ticking: s.create_rw_signal(false),
        }
    }
}

/// A command of the thread shown in the list: the call `n` of the step `answer` opened there, gone to and given the
/// keys, the Tasks view shown at its list.
pub(super) fn show(ui: Ui, answer: Answer, n: usize) {
    let Some(id) = ui.items.with_untracked(|l| {
        l.iter().find_map(|i| match &i.kind {
            Kind::Assistant(a) if *a == answer => Some(i.id),
            _ => None,
        })
    }) else {
        return;
    };
    focus(ui, Key::Call(id, n));
}

fn focus(ui: Ui, key: Key) {
    let a = ui.state::<Activity>();
    a.open.update(|o| {
        o.insert(key);
    });
    let n = a.focus.with_untracked(|f| f.map_or(0, |(_, n)| n + 1));
    a.focus.set(Some((key, n)));
    // The list, not a task's detail.
    crate::tasks_panel::back_to_list(ui);
    ui.reveal(View::Tasks);
}

/// Show in chat: the step a command is of brought into view in the thread (drawn again when it was let go), its
/// line opened (also when calls are hidden), and flashed.
fn show_in_chat(ui: Ui, step: u64) {
    let lead = ui.items.with_untracked(|l| {
        let mut at = l.iter().position(|i| i.id == step)?;
        if let Kind::Assistant(a) = &l[at].kind
            && a.follows.get_untracked()
        {
            at = super::tools::lead_before(l, at)?;
        }
        match &l[at].kind {
            Kind::Assistant(a) => Some((l[at].id, *a)),
            _ => None,
        }
    });
    let Some((id, a)) = lead else { return };
    if a.open.get_untracked() != Some(true) {
        a.open.set(Some(true));
    }
    ui.reveal(View::Agent);
    super::question::go_to(ui, id);
}

/// The clock of the rows that run, while any does.
fn clock(ui: Ui, a: Activity, any: impl Fn() -> bool + 'static) {
    if a.ticking.get_untracked() {
        return;
    }
    a.ticking.set(true);
    fn go(ui: Ui, a: Activity, any: std::rc::Rc<dyn Fn() -> bool>) {
        crate::anim::after(ui, 10, move || {
            if !any() {
                a.ticking.set(false);
                return;
            }
            a.tick.update(|n| *n += 1);
            go(ui, a, any);
        });
    }
    go(ui, a, std::rc::Rc::new(any));
}

/// The Commands list, for the top of the Tasks view. Its rows are worked out only while the view is on screen.
pub(crate) fn section(ui: Ui, send: Send) -> impl IntoView {
    let (t, a) = (ui.colors, ui.state::<Activity>());
    let shown = create_memo(move |_| ui.view_shown(View::Tasks));
    let jobs = jobs_bar::jobs(ui);
    let all = create_memo(move |_| {
        if !shown.get() {
            return Vec::new();
        }
        let running = ui.running.get();
        ui.items.with(|l| jobs.with(|j| commands(l, j, running)))
    });
    create_effect(move |_| {
        if all.with(|cs| cs.iter().any(|c| c.state == State::Running)) {
            clock(ui, a, move || {
                all.try_with_untracked(|cs| cs.is_some_and(|cs| cs.iter().any(|c| c.state == State::Running)))
            });
        }
    });
    let keys = create_memo(move |_| all.with(|cs| cs.iter().map(|c| c.key).collect::<Vec<_>>()));
    let title = h_stack((
        label(|| "Commands").style(move |s| bold(caps(s)).color(t.get().desc)),
        label(move || all.with(|cs| if cs.is_empty() { String::new() } else { format!("\u{b7} {}", heading(cs)) }))
            .style(move |s| s.font_size(11.0).color(t.get().desc)),
    ))
    .style(|s| s.gap(6.0).items_center().padding_horiz(20.0).padding_vert(6.0));
    let none = label(|| NONE_YET).style(move |s| {
        s.font_size(12.0)
            .line_height(1.4)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .padding_horiz(20.0)
            .padding_bottom(6.0)
            .apply_if(keys.with(|k| !k.is_empty()), |s| s.hide())
    });
    let rows = dyn_stack(move || keys.get(), |k: &Key| *k, move |k| row(ui, send.clone(), all, k))
        .style(|s| s.flex_col().width_full());
    v_stack((title, none, rows)).style(|s| s.width_full().padding_bottom(4.0))
}

/// A command's row: its state's icon, its command, where it stands, Show in chat (and Stop for a job that runs);
/// opened, its output.
fn row(ui: Ui, send: Send, all: floem::reactive::Memo<Vec<Command>>, key: Key) -> impl IntoView {
    let (t, a) = (ui.colors, ui.state::<Activity>());
    let me = create_memo(move |_| all.with(|cs| cs.iter().find(|c| c.key == key).cloned()));
    let state = create_memo(move |_| me.with(|m| m.as_ref().map_or(State::Done, |m| m.state)));
    let job = create_memo(move |_| me.with(|m| m.as_ref().and_then(|m| m.job.as_ref().map(|j| (j.id, j.running())))));
    let is_open = create_memo(move |_| a.open.with(|o| o.contains(&key)));
    let ask_send = send.clone();
    let toggle = move || {
        let opening = !is_open.get_untracked();
        a.open.update(|o| {
            if opening {
                o.insert(key);
            } else {
                o.remove(&key);
            }
        });
        if opening && let Some((id, _)) = job.get_untracked() {
            jobs_bar::ask(&ask_send, id);
        }
    };
    let words = create_memo(move |_| {
        if state.get() == State::Running {
            a.tick.with(|_| ());
        }
        me.with(|m| m.as_ref().map(|m| words(m, unix_ms())).unwrap_or_default())
    });
    let mark = dyn_container(
        move || state.get(),
        move |s| {
            if s == State::Running {
                return crate::widgets::spin::spinner(
                    14.0,
                    move || (!crate::accessibility::still(ui)).then(|| a.tick.get()),
                    move || t.get().icon,
                )
                .into_any();
            }
            let name = match s {
                State::Waiting => "question",
                State::Done => "check",
                State::Failed => "error",
                _ => "circle-slash",
            };
            icon(name, 14.0)
                .style(move |st| {
                    let c = t.get();
                    match s {
                        State::Done => st.color(c.ok),
                        State::Failed => st.color(c.error),
                        _ => st.color(c.desc),
                    }
                })
                .into_any()
        },
    )
    .style(|s| s.width(14.0).height(14.0).items_center().justify_center().flex_shrink(0.0_f32));
    // Reached by the keys as the row is (Enter and Space are its click), its ring the rows'; a hidden one is passed.
    let link = |words: &'static str| {
        label(move || words).keyboard_navigable().class(crate::accessibility::FocusRow).style(move |s| {
            let c = t.get();
            s.font_size(12.0)
                .color(c.link)
                .cursor(CursorStyle::Pointer)
                .flex_shrink(0.0_f32)
                .hover(|s| s.color(c.link_active))
        })
    };
    let in_chat = link("Show in chat")
        .on_click_stop(move |_| {
            if let Key::Call(step, _) = key {
                show_in_chat(ui, step);
            }
        })
        .style(move |s| s.apply_if(!matches!(key, Key::Call(..)), |s| s.hide()));
    let stop_send = send.clone();
    let stop = link("Stop")
        .on_click_stop(move |_| {
            if let Some((id, true)) = job.get_untracked() {
                stop_send(json!({"type": "stop_job", "id": id}));
            }
        })
        .style(move |s| s.apply_if(job.get().is_none_or(|(_, running)| !running), |s| s.hide()));
    let head = h_stack((
        dyn_container(move || is_open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0)),
        mark,
        label(move || me.with(|m| m.as_ref().map(|m| m.command.clone()).unwrap_or_default())).style(|s| {
            s.font_family(MONO_FONT.clone())
                .font_size(12.0)
                .text_ellipsis()
                .min_width(72.0)
                .flex_grow(1.0_f32)
                .flex_basis(0.0)
        }),
        // Where it stands gives way before the command does.
        label(move || words.get())
            .style(move |s| s.font_size(12.0).color(t.get().desc).text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)),
        stop,
        in_chat,
    ))
    // Reached by the keys: Enter and Space are its click (Floem gives a focused view's click those keys).
    .keyboard_navigable()
    .class(crate::accessibility::FocusRow)
    .on_click_stop(move |_| toggle())
    .style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .width_full()
            .min_width(0.0)
            .padding_horiz(20.0)
            .padding_vert(4.0)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .hover(|s| s.background(c.list_hover))
            .apply_if(a.focus.with(|f| f.is_some_and(|(k, _)| k == key)), |s| s.background(c.list_inactive))
    });
    // Gone to (a terminal icon, Show Commands): in view, with the keys.
    let head_id = head.id();
    create_effect(move |_| {
        if a.focus.with(|f| f.is_some_and(|(k, _)| k == key)) {
            floem::action::exec_after(std::time::Duration::from_millis(0), move |_| {
                head_id.scroll_to(None);
                head_id.request_focus();
            });
        }
    });
    let output = jobs_bar::output(ui);
    let out = dyn_container(
        move || is_open.get(),
        move |o| {
            if !o {
                return empty().into_any();
            }
            let text = create_memo(move |_| match job.get() {
                Some((id, _)) => output.with(|o| o.get(&id).cloned()).unwrap_or_default(),
                None => me.with(|m| {
                    m.as_ref()
                        .map(|m| if m.cut { format!("{}\n…", m.text) } else { m.text.clone() })
                        .unwrap_or_default()
                }),
            });
            scroll(
                label(move || {
                    text.with(
                        |t| if t.trim().is_empty() { "No output yet.".to_string() } else { t.trim_end().to_string() },
                    )
                })
                .style(move |s| {
                    s.font_family(MONO_FONT.clone())
                        .font_size(12.0)
                        .line_height(1.4)
                        .text_overflow(TextOverflow::Wrap)
                        .min_width(0.0)
                }),
            )
            .style(move |s| {
                let c = t.get();
                s.max_height(240.0)
                    .width_full()
                    .min_width(0.0)
                    .margin_left(40.0)
                    .margin_right(12.0)
                    .margin_vert(2.0)
                    .padding_horiz(8.0)
                    .padding_vert(4.0)
                    .border_left(1.0)
                    .border_color(c.widget_border)
                    .background(c.code)
            })
            .into_any()
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    v_stack((head, out)).style(|s| s.width_full().min_width(0.0))
}

/// What it adds to the window's registries, once at start: Show Commands.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{self, command};
    commands::add(
        command(SHOW, "Chat", "Show Commands", |ui, _| {
            crate::tasks_panel::back_to_list(ui);
            ui.reveal(View::Tasks);
        })
        .when(|ui| ui.available(View::Tasks)),
    );
}

/// The session's messages are read by the calls' steps and the jobs bar: none is taken here.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_commands_exit_code_and_its_job_are_read_as_shell_rs_writes_them() {
        assert_eq!(exit_of("Exit code 0\n(no output)"), Some(0));
        assert_eq!(exit_of("Exit code 101\nerror[E0425]: cannot find value"), Some(101));
        assert_eq!(exit_of("Exit code 137: killed by SIGKILL\n…"), Some(137));
        assert_eq!(exit_of("Ended by a signal\n"), None);
        assert_eq!(
            exit_of("Stopped after 600 s (its limit). Give a longer timeout (at most 600), or run it in parts.\n"),
            None
        );
        assert_eq!(exit_of("hello\nExit code 3"), None, "only the head says it");
        let untimed = "Job 4 runs with no time limit. You are told when it ends, with its exit code and the end of its \
                       output, and carry on then; meanwhile go on with other work, or end your answer. command_output \
                       with job 4 reads its latest output.";
        assert_eq!(job_of(untimed), Some(4));
        assert_eq!(
            job_of("Job 12 runs in the background until stopped (stop_command with job 12). Its first output:\n"),
            Some(12)
        );
        assert_eq!(job_of("Job 3 ended already, with exit code 1. Its first output:\nboom"), Some(3));
        assert_eq!(job_of("Exit code 0\nJob 5 runs"), None);
        assert_eq!(job_of("Job 7 was stopped."), None, "stop_command's result is no job's start");
    }

    fn step(ui: Ui, calls: Vec<Tool>) -> Item {
        let item = Item { id: ui.id(), kind: Kind::assistant(ui.scope) };
        if let Kind::Assistant(a) = &item.kind {
            a.tools.set(calls);
        }
        item
    }

    fn shell(command: &str, text: &str, ok: bool) -> Tool {
        Tool {
            name: "run_shell".into(),
            subject: command.into(),
            arguments: json!({"command": command}),
            done: true,
            ok,
            text: text.into(),
            ms: 12_400,
            ..Tool::default()
        }
    }

    #[test]
    fn the_list_is_the_threads_commands_with_their_jobs_those_running_first_then_the_newest() {
        let ui = Ui::new();
        let read = Tool { name: "read_file".into(), done: true, ok: true, ..Tool::default() };
        let items = vec![
            step(ui, vec![shell("cargo build", "Exit code 0\nok", true), read]),
            step(ui, vec![shell("make", "Job 2 runs with no time limit. You are told when it ends…", true)]),
            // Read back after a restart: its stored head says it failed.
            step(ui, vec![Tool { ok: false, ..shell("cargo test", "Exit code 101\nfailed", false) }]),
        ];
        let ids: Vec<u64> = items.iter().map(|i| i.id).collect();
        let jobs = vec![
            Job { id: 1, command: "npm run dev".into(), status: "running".into(), started_ms: 0, ..Job::default() },
            Job {
                id: 2,
                command: "make".into(),
                status: "ended".into(),
                exit: Some(2),
                started_ms: 1_000,
                ended_ms: Some(13_400),
                ..Job::default()
            },
        ];
        let all = commands(&items, &jobs, false);
        let keys: Vec<Key> = all.iter().map(|c| c.key).collect();
        assert_eq!(keys, [Key::Job(1), Key::Call(ids[2], 0), Key::Call(ids[1], 0), Key::Call(ids[0], 0)]);
        assert_eq!(words(&all[1], 0), "exit code 101 \u{b7} 12.4s");
        assert_eq!((all[1].state, all[1].exit), (State::Failed, Some(101)));
        // The call that became job 2 says the job's end: its exit code and how long it ran.
        assert_eq!((all[2].state, words(&all[2], 0)), (State::Failed, "exit code 2 \u{b7} 12.4s".to_string()));
        assert_eq!(words(&all[3], 0), "exit code 0 \u{b7} 12.4s");
        assert_eq!(words(&all[0], 192_000), "running, no time limit \u{b7} 3m 12s");
        assert_eq!(heading(&all), "4, 1 running");
        assert_eq!(all[0].command, "npm run dev");
        // A command still running in a turn that runs leads the list; one not allowed says so.
        let more = vec![
            step(ui, vec![Tool { done: false, ..shell("sleep 5", "", true) }]),
            step(ui, vec![Tool { status: "denied".into(), ..shell("rm -rf /", "Not allowed.", false) }]),
        ];
        let now = commands(&more, &[], true);
        assert_eq!((now[0].state, words(&now[0], 0)), (State::Running, "running".to_string()));
        assert_eq!(words(&now[1], 0), "not allowed");
        assert!(commands(&[], &[], false).is_empty());
    }
}
