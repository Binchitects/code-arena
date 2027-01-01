//! The job's bar over the input, beside the plan's and the checklist's: the job this session works on (the driver's
//! `tasks{job}`, crates/ca-cli/src/ide_job_board.rs) with its goal, its status and how many of its steps are done; a
//! click opens it to the steps. A step's mark cycles its status and its pencil changes its words: each is a `job_step`
//! message, which the driver writes into the plan's file, so the change stays and the agent reads it at its next `plan`
//! call. Cancel asks the driver to end the job. The commands "Jobs: Resume a Job…" and "Jobs: New Job…" work with the
//! driver's `job_list`, `job_resume` and `job_new`.

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::TextOverflow;
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, label, v_stack};
use serde_json::{Value, json};

use super::control;
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::{bold, quick, toast};

pub const RESUME: &str = "codeArena.jobs.resume";
pub const NEW: &str = "codeArena.jobs.new";

/// A step as the bar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub number: u64,
    pub title: String,
    /// `todo`, `doing`, `blocked` or `done`.
    pub status: String,
}

/// A job as the bar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub goal: String,
    pub status: String,
    pub steps: Vec<Step>,
}

impl Job {
    pub fn done(&self) -> usize {
        self.steps.iter().filter(|s| s.status == "done").count()
    }

    /// Over: not cancelled again, and not resumed unless a step is left.
    pub fn over(&self) -> bool {
        matches!(self.status.as_str(), "done" | "failed" | "cancelled")
    }
}

/// A job in a message (a `tasks`' `job`, or one of `job_list`'s `jobs`); none for null or what has no id.
pub fn job_of(v: &Value) -> Option<Job> {
    let id = v["id"].as_str().filter(|i| !i.is_empty())?.to_string();
    let steps = v["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(Step {
                number: s["number"].as_u64()?,
                title: s["title"].as_str().unwrap_or("").to_string(),
                status: s["status"].as_str().unwrap_or("todo").to_string(),
            })
        })
        .collect();
    Some(Job {
        id,
        goal: v["goal"].as_str().unwrap_or("").to_string(),
        status: v["status"].as_str().unwrap_or("planned").to_string(),
        steps,
    })
}

/// The status a click on a step's mark gives it: to do, doing, done, blocked, and round.
pub fn next_status(now: &str) -> &'static str {
    match now {
        "todo" => "doing",
        "doing" => "done",
        "done" => "blocked",
        _ => "todo",
    }
}

/// The message for one step's change.
pub fn step_message(job: &str, number: u64, change: (&str, &str)) -> Value {
    json!({"type": "job_step", "id": job, "number": number, change.0: change.1})
}

/// " · 2 of 5 steps done".
pub fn said(j: &Job) -> String {
    if j.steps.is_empty() { " · no steps yet".into() } else { format!(" · {} of {} done", j.done(), j.steps.len()) }
}

#[derive(Clone, Copy)]
struct Bar {
    job: RwSignal<Option<Job>>,
    open: RwSignal<bool>,
    /// "Resume a Job" asked for the list, and waits for it.
    picking: RwSignal<bool>,
}

impl crate::ext::State for Bar {
    fn new(ui: Ui) -> Self {
        Bar {
            job: ui.scope.create_rw_signal(None),
            open: ui.scope.create_rw_signal(false),
            picking: ui.scope.create_rw_signal(false),
        }
    }
}

fn view(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let Bar { job, open, .. } = ui.state::<Bar>();
    let words = move |f: fn(&Job) -> String| move || job.with(|j| j.as_ref().map(f).unwrap_or_default());
    let chevron =
        dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0).into_any());
    let line = h_stack((
        chevron,
        label(|| "Job").style(move |s| bold(s).font_size(12.0)),
        label(words(|j| j.goal.lines().next().unwrap_or("").to_string()))
            .style(|s| s.font_size(12.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
        label(words(|j| format!("{}{}", j.status, said(j))))
            .style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
    ));
    let line = control(t, line, move || open.update(|o| *o = !*o)).style(|s| s.gap(5.0).items_center().width_full());
    let fill = empty().style(move |s| {
        let pct = job.with(|j| j.as_ref().map_or(0.0, |j| 100.0 * j.done() as f64 / j.steps.len().max(1) as f64));
        s.height_full().width_pct(pct).background(t.get().progress)
    });
    let track = h_stack((fill,)).style(move |s| {
        let c = t.get();
        s.height(2.0).width_full().margin_top(4.0).background(crate::widgets::mix(c.widget, c.fg, 0.15))
    });
    let shown = create_memo(move |_| open.get());
    let steps_send = send.clone();
    let items = dyn_container(
        move || shown.get(),
        move |o| {
            if !o {
                return empty().into_any();
            }
            let (send, cancel) = (steps_send.clone(), steps_send.clone());
            let steps = dyn_stack(
                move || job.with(|j| j.as_ref().map(|j| j.steps.clone()).unwrap_or_default()),
                |s: &Step| format!("{}|{}|{}", s.number, s.status, s.title),
                move |s| step(ui, send.clone(), job, s),
            )
            .style(|s| s.flex_col().gap(2.0).margin_top(6.0).width_full());
            let cancel_row = control(
                t,
                label(|| "Cancel this job").style(move |s| s.font_size(12.0).color(t.get().desc)),
                move || {
                    if let Some(j) = job.get_untracked().filter(|j| !j.over()) {
                        cancel(json!({"type": "job_cancel", "id": j.id}));
                    }
                },
            );
            v_stack((steps, cancel_row)).style(|s| s.gap(4.0).width_full()).into_any()
        },
    );
    v_stack((line, track, items)).style(move |s| super::bar(t, s).apply_if(job.with(Option::is_none), |s| s.hide()))
}

/// A step under the bar: its mark (a click gives it the next status), its words and a pencil to change them.
fn step(ui: Ui, send: Send, job: RwSignal<Option<Job>>, s: Step) -> impl IntoView {
    let t = ui.colors;
    let status = s.status.clone();
    let words = format!("{}. {}", s.number, crate::bidi::isolate(&s.title));
    let (mark_send, edit_send) = (send.clone(), send);
    let (n, now, title) = (s.number, s.status.clone(), s.title.clone());
    let mark = control(
        t,
        icon(crate::plan_view::mark(&status, &t.get_untracked()).0, 14.0)
            .style(move |st| st.color(crate::plan_view::mark(&status, &t.get()).1)),
        move || {
            if let Some(j) = job.get_untracked() {
                mark_send(step_message(&j.id, n, ("status", next_status(&now))));
            }
        },
    );
    let pencil = control(t, icon("edit", 13.0), move || {
        let Some(j) = job.get_untracked() else { return };
        let (send, id) = (edit_send.clone(), j.id);
        quick::input(&format!("Step {n}"))
            .value(&title)
            .prompt("What the step says; the agent's plan is changed with it")
            .validate(|v| v.trim().is_empty().then(|| "A step needs its words.".to_string()))
            .open(ui, move |v| {
                if let Some(v) = v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
                    send(step_message(&id, n, ("title", &v)));
                }
            });
    });
    h_stack((
        mark,
        label(move || words.clone())
            .style(|s| s.font_size(12.0).min_width(0.0).flex_grow(1.0_f32).text_overflow(TextOverflow::Wrap)),
        pencil,
    ))
    .style(|s| s.gap(6.0).items_center().padding_left(19.0))
}

/// What it adds to the window's registries, once at start: its bar over the input, and two commands.
pub fn register(_ui: Ui, send: &Send) {
    let send = send.clone();
    super::slots::add(super::slots::Slot::Bars, "job", 13, move |ui, _| view(ui, send.clone()).into_any());
    use crate::commands::{add, command};
    add(command(RESUME, "Jobs", "Resume a Job...", |ui, send| {
        ui.state::<Bar>().picking.set(true);
        send(json!({"type": "job_list"}));
    }));
    add(command(NEW, "Jobs", "New Job...", |ui, send| {
        let send = send.clone();
        quick::input("New Job")
            .placeholder("What is it to do?")
            .prompt("The job's goal. Resume a Job takes it up")
            .validate(|v| v.trim().is_empty().then(|| "Say what the job is to do.".to_string()))
            .open(ui, move |goal| {
                if let Some(g) = goal.map(|g| g.trim().to_string()).filter(|g| !g.is_empty()) {
                    send(json!({"type": "job_new", "goal": g}));
                }
            });
    }));
}

/// The session's messages of its tasks and the jobs' replies, taken in. Never taken away (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let bar = ui.state::<Bar>();
    match m["type"].as_str().unwrap_or("") {
        "tasks" => {
            let now = job_of(&m["job"]);
            // Set only when it changed: the bar draws again on every set.
            if bar.job.with_untracked(|j| *j != now) {
                bar.job.set(now);
            }
        }
        "job_list" if bar.picking.get_untracked() => {
            bar.picking.set(false);
            let jobs: Vec<Job> = m["jobs"].as_array().into_iter().flatten().filter_map(job_of).collect();
            let items: Vec<_> = jobs
                .iter()
                .filter(|j| !j.over() || j.steps.iter().any(|s| s.status != "done"))
                .map(|j| {
                    quick::item(&j.id, j.goal.lines().next().unwrap_or("")).description(&format!(
                        "{}{}",
                        j.status,
                        said(j)
                    ))
                })
                .collect();
            if items.is_empty() {
                toast::info(ui, "There is no job to resume: New Job makes one.");
            } else {
                let send = send.clone();
                quick::pick("Resume a Job").placeholder("The job to take up").items(items).open(ui, move |c| {
                    if let Some(id) = c.map(|c| c.id) {
                        send(json!({"type": "job_resume", "id": id}));
                    }
                });
            }
        }
        "job_step" | "job_cancel" | "job_new" | "job_resume" | "job_attach" => {
            if let Some(e) = m["error"].as_str() {
                toast::error(ui, e);
            } else if m["type"] == "job_new" {
                toast::info(ui, "The job is made: Resume a Job takes it up.");
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_read_from_tasks_with_its_steps_and_null_is_none() {
        let m = json!({"type": "tasks", "job": {"id": "j1", "goal": "Stream it\nmore", "status": "running",
            "steps": [{"number": 1, "title": "Read", "status": "done"}, {"number": 2, "title": "Write"}, {"title": "no number"}]}});
        let j = job_of(&m["job"]).expect("job");
        assert_eq!((j.steps.len(), j.done(), j.steps[1].status.as_str()), (2, 1, "todo"));
        assert_eq!(said(&j), " · 1 of 2 done");
        assert!(!j.over());
        assert_eq!(job_of(&json!({"type": "tasks", "job": null})["job"]), None);
        assert_eq!(job_of(&json!({"id": ""})), None);
        assert_eq!(said(&job_of(&json!({"id": "x"})).expect("job")), " · no steps yet");
    }

    #[test]
    fn a_click_on_a_mark_goes_round_the_statuses_and_a_change_names_the_job_and_the_step() {
        let round: Vec<&str> = ["todo", "doing", "done", "blocked"].iter().map(|s| next_status(s)).collect();
        assert_eq!(round, ["doing", "done", "blocked", "todo"]);
        assert_eq!(
            step_message("j1", 3, ("title", "New words")),
            json!({"type": "job_step", "id": "j1", "number": 3, "title": "New words"})
        );
        assert_eq!(step_message("j1", 3, ("status", "done"))["status"], "done");
    }

    #[test]
    fn a_job_that_is_over_is_not_cancelled_again() {
        for (s, over) in [
            ("running", false),
            ("blocked", false),
            ("planned", false),
            ("done", true),
            ("failed", true),
            ("cancelled", true),
        ] {
            assert_eq!(job_of(&json!({"id": "a", "status": s})).expect("job").over(), over, "{s}");
        }
    }
}
