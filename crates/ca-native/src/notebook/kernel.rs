//! A notebook's kernel, as the window has it: the cells asked to run are queued (`[*]`) and sent to the driver's
//! kernel one at a time (`nb_execute`), their outputs put in as they come (`nb_start`, `nb_output`, `nb_done`), and
//! the rest of the queue goes back to idle when a cell fails, as VS Code's Run All stops at the first failure.
//! Interrupt stops the cell running and the cells waiting; Restart asks first, as VS Code does, since the
//! variables go with it. The toolbar's label is the kernel's name as the driver says it (`nb_kernel`, asked when
//! a notebook is opened). In Restricted Mode a line over the cells says why they cannot run.
//!
//! The driver's side is `ca-cli/src/ide_notebook.rs`. The notebook editor (`mod.rs`) calls this part's `register`
//! and `take` from its own.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, h_stack, label};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::{Kernel, Run, book, is_notebook, set_kernel, set_outputs, set_run};
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::dialog;

/// What the line over a notebook's cells says in Restricted Mode.
const NOT_TRUSTED: &str = "This folder is not trusted, so the notebook's cells cannot run.";

/// A notebook's cells waiting to run, and the one sent.
#[derive(Debug, Default)]
struct Queue {
    waiting: VecDeque<(u64, String)>,
    sent: Option<Sent>,
}

/// The cell sent to the kernel: its run's id, its key, and whether the kernel began it.
#[derive(Clone, Debug, PartialEq)]
struct Sent {
    run: String,
    key: u64,
    started: bool,
}

/// A cell to send: its notebook, run and code.
#[derive(Debug, PartialEq)]
struct Next {
    run: String,
    key: u64,
    code: String,
}

/// What became of a cell that ended: its key, whether the kernel had begun it, the cells it took back to idle, and
/// the next to send.
#[derive(Debug, PartialEq)]
struct Ended {
    key: u64,
    started: bool,
    idle: Vec<u64>,
    next: Option<Next>,
}

/// The queues of the window's notebooks, by their paths. Run ids begin with the window's own mark, as every window
/// is told of every run.
#[derive(Debug, Default)]
struct Queues {
    mark: String,
    runs: u64,
    of: HashMap<String, Queue>,
}

impl Queues {
    fn new(mark: String) -> Queues {
        Queues { mark, ..Queues::default() }
    }

    /// The next cell of a notebook's, taken out to be sent, when none is sent.
    fn next(&mut self, path: &str) -> Option<Next> {
        let q = self.of.get_mut(path)?;
        if q.sent.is_some() {
            return None;
        }
        let (key, code) = q.waiting.pop_front()?;
        self.runs += 1;
        let run = format!("{}.{}", self.mark, self.runs);
        q.sent = Some(Sent { run: run.clone(), key, started: false });
        Some(Next { run, key, code })
    }

    /// Cells asked to run: the keys newly queued (one waiting or running already is not queued again), and the
    /// cell to send now.
    fn add(&mut self, path: &str, cells: Vec<(u64, String)>) -> (Vec<u64>, Option<Next>) {
        let q = self.of.entry(path.to_string()).or_default();
        let mut queued = Vec::new();
        for (key, code) in cells {
            let busy = q.sent.as_ref().is_some_and(|s| s.key == key) || q.waiting.iter().any(|(k, _)| *k == key);
            if !busy {
                q.waiting.push_back((key, code));
                queued.push(key);
            }
        }
        (queued, self.next(path))
    }

    /// The kernel began a run of this window's: the cell's key.
    fn started(&mut self, path: &str, run: &str) -> Option<u64> {
        let s = self.of.get_mut(path)?.sent.as_mut().filter(|s| s.run == run)?;
        s.started = true;
        Some(s.key)
    }

    /// The cell a run of this window's is.
    fn key_of(&self, path: &str, run: &str) -> Option<u64> {
        self.of.get(path)?.sent.as_ref().filter(|s| s.run == run).map(|s| s.key)
    }

    /// A run ended: when it failed, the cells waiting go back to idle; else the next is sent.
    fn done(&mut self, path: &str, run: &str, ok: bool) -> Option<Ended> {
        let q = self.of.get_mut(path)?;
        let s = q.sent.take_if(|s| s.run == run)?;
        let idle = if ok { Vec::new() } else { q.waiting.drain(..).map(|(k, _)| k).collect() };
        Some(Ended { key: s.key, started: s.started, idle, next: self.next(path) })
    }

    /// The cells waiting taken back (an interrupt, a restart): their keys.
    fn clear(&mut self, path: &str) -> Vec<u64> {
        self.of.get_mut(path).map(|q| q.waiting.drain(..).map(|(k, _)| k).collect()).unwrap_or_default()
    }
}

/// A cell's outputs with one more: a stream's text is joined to the stream before it of the same name, as Jupyter's
/// frontends show it (nbformat's text may be a string or a list of them).
fn merged(outputs: &[Value], output: Value) -> Vec<Value> {
    let mut all = outputs.to_vec();
    let text = |v: &Value| match v {
        Value::Array(parts) => parts.iter().filter_map(Value::as_str).collect::<String>(),
        v => v.as_str().unwrap_or("").to_string(),
    };
    if output["output_type"] == "stream"
        && let Some(last) = all.last_mut()
        && last["output_type"] == "stream"
        && last["name"] == output["name"]
    {
        last["text"] = json!(text(&last["text"]) + &text(&output["text"]));
        return all;
    }
    all.push(output);
    all
}

/// What the window keeps of the kernels.
#[derive(Clone, Copy)]
struct Kernels {
    /// Each notebook's kernel's name, as the driver said it.
    names: RwSignal<HashMap<String, String>>,
    /// The notebooks whose kernel was asked about.
    asked: RwSignal<HashSet<String>>,
    queues: RwSignal<Queues>,
}

impl crate::ext::State for Kernels {
    fn new(ui: Ui) -> Kernels {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let mark = format!("{:x}-{:x}", std::process::id(), nanos & 0xffff_ffff);
        Kernels {
            names: ui.scope.create_rw_signal(HashMap::new()),
            asked: ui.scope.create_rw_signal(HashSet::new()),
            queues: ui.scope.create_rw_signal(Queues::new(mark)),
        }
    }
}

fn execute(send: &Send, path: &str, next: Option<Next>) {
    if let Some(n) = next {
        send(json!({"type": "nb_execute", "path": path, "run": n.run, "code": n.code}));
    }
}

/// Cells asked to run: queued, and the first sent.
fn run(ui: Ui, send: &Send, path: &str, cells: Vec<(u64, String)>) {
    let k = ui.state::<Kernels>();
    let (queued, next) = k.queues.try_update(|q| q.add(path, cells)).unwrap_or_default();
    for key in queued {
        set_run(ui, path, key, Run::Queued);
    }
    execute(send, path, next);
}

/// The cells waiting go back to idle.
fn clear(ui: Ui, path: &str) {
    let idle = ui.state::<Kernels>().queues.try_update(|q| q.clear(path)).unwrap_or_default();
    for key in idle {
        set_run(ui, path, key, Run::Idle);
    }
}

fn interrupt(ui: Ui, send: &Send, path: &str) {
    clear(ui, path);
    send(json!({"type": "nb_interrupt", "path": path}));
}

fn restart(ui: Ui, send: &Send, path: &str) {
    let (send, path) = (send.clone(), path.to_string());
    dialog::ask("Do you want to restart the kernel?")
        .detail("All variables will be lost.")
        .button("Restart")
        .open(ui, move |a| {
            if a.yes() {
                clear(ui, &path);
                send(json!({"type": "nb_restart", "path": path}));
            }
        });
}

/// What the toolbar says of a notebook's kernel.
fn name(ui: Ui, path: &str) -> String {
    ui.state::<Kernels>().names.with(|n| n.get(path).cloned()).unwrap_or_else(|| "Python".into())
}

/// The line over a notebook's cells in Restricted Mode: why they cannot run, and Manage.
pub fn notice(ui: Ui, send: &Send) -> AnyView {
    let t = ui.colors;
    let send = send.clone();
    h_stack((
        icon("shield", 16.0).style(move |s| s.flex_shrink(0.0_f32).margin_right(6.0).color(t.get().banner_icon)),
        label(|| NOT_TRUSTED.to_string())
            .style(|s| s.flex_shrink(1.0_f32).min_width(0.0).font_size(12.0).text_overflow(TextOverflow::Ellipsis)),
        label(|| "Manage".to_string()).on_click_stop(move |_| crate::trust::manage(ui, &send)).style(move |s| {
            let c = t.get();
            s.font_size(12.0)
                .margin_left(10.0)
                .cursor(CursorStyle::Pointer)
                .color(c.banner_fg)
                .hover(|s| s.color(c.banner_icon))
        }),
        container(floem::views::empty()).style(|s| s.flex_grow(1.0_f32)),
    ))
    .style(move |s| {
        let c = t.get();
        s.width_full()
            .height(26.0)
            .flex_shrink(0.0_f32)
            .padding_horiz(8.0)
            .items_center()
            .background(c.banner_bg)
            .color(c.banner_fg)
            .apply_if(!crate::trust::restricted(ui), |s| s.hide())
    })
    .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, _send: &Send) {
    let _ = ui.state::<Kernels>();
    set_kernel(Kernel {
        run: Rc::new(run),
        interrupt: Rc::new(interrupt),
        restart: Rc::new(restart),
        label: Rc::new(name),
    });
}

/// The kernels' messages; none is taken away (a refusal for Restricted Mode is the trust part's to say).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let path = m["path"].as_str().unwrap_or("");
    let run = m["run"].as_str().unwrap_or("");
    let k = ui.state::<Kernels>();
    match m["type"].as_str().unwrap_or("") {
        "file" if is_notebook(path) && m["error"].is_null() => {
            if !k.asked.with_untracked(|a| a.contains(path)) {
                k.asked.update(|a| {
                    a.insert(path.to_string());
                });
                send(json!({"type": "nb_kernel", "path": path}));
            }
        }
        "nb_kernel" => {
            let name = m["name"].as_str().unwrap_or("Python").to_string();
            if k.names.with_untracked(|n| n.get(path) != Some(&name)) {
                k.names.update(|n| {
                    n.insert(path.to_string(), name);
                });
            }
        }
        "nb_start" => {
            if let Some(key) = k.queues.try_update(|q| q.started(path, run)).flatten() {
                set_run(ui, path, key, Run::Running);
                set_outputs(ui, path, key, Vec::new(), m["count"].as_u64());
            }
        }
        "nb_output" => {
            if let Some(key) = k.queues.with_untracked(|q| q.key_of(path, run))
                && let Some(l) = book(ui, path).and_then(|b| b.live(key))
            {
                let all = l.outputs.with_untracked(|o| merged(o, m["output"].clone()));
                set_outputs(ui, path, key, all, l.count.get_untracked());
            }
        }
        "nb_done" => {
            if let Some(e) = k.queues.try_update(|q| q.done(path, run, m["ok"] == true)).flatten() {
                let ran = if e.started { Run::Done(m["ok"] == true) } else { Run::Idle };
                set_run(ui, path, e.key, ran);
                for key in e.idle {
                    set_run(ui, path, key, Run::Idle);
                }
                execute(send, path, e.next);
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(keys: &[u64]) -> Vec<(u64, String)> {
        keys.iter().map(|k| (*k, format!("cell {k}"))).collect()
    }

    #[test]
    fn cells_run_one_at_a_time_and_a_failure_stops_the_rest() {
        let mut q = Queues::new("w".into());
        let (queued, next) = q.add("n.ipynb", cells(&[1, 2, 3]));
        assert_eq!(queued, vec![1, 2, 3]);
        let first = next.expect("sent");
        assert_eq!((first.run.as_str(), first.key, first.code.as_str()), ("w.1", 1, "cell 1"));
        // Asked again while waiting or running: not queued twice.
        assert_eq!(q.add("n.ipynb", cells(&[1, 3])), (vec![], None));
        assert_eq!(q.key_of("n.ipynb", "w.1"), Some(1));
        assert_eq!(q.started("n.ipynb", "other.1"), None);
        assert_eq!(q.started("n.ipynb", "w.1"), Some(1));
        let e = q.done("n.ipynb", "w.1", true).expect("ended");
        assert_eq!((e.key, e.started, e.idle.len()), (1, true, 0));
        assert_eq!(e.next.as_ref().map(|n| n.key), Some(2));
        let e = q.done("n.ipynb", "w.2", false).expect("ended");
        assert_eq!((e.key, e.started, e.idle, e.next), (2, false, vec![3], None));
        assert_eq!(q.done("n.ipynb", "w.2", true), None);
    }

    #[test]
    fn a_clear_takes_back_what_waits_only() {
        let mut q = Queues::new("w".into());
        let _ = q.add("a.ipynb", cells(&[1, 2]));
        let _ = q.add("b.ipynb", cells(&[7]));
        assert_eq!(q.clear("a.ipynb"), vec![2]);
        assert_eq!(q.key_of("a.ipynb", "w.1"), Some(1));
        assert_eq!(q.key_of("b.ipynb", "w.2"), Some(7));
        assert_eq!(q.clear("none.ipynb"), Vec::<u64>::new());
    }

    #[test]
    fn streams_join_as_jupyter_shows_them() {
        let was = vec![json!({"output_type": "stream", "name": "stdout", "text": ["a\n", "b"]})];
        let all = merged(&was, json!({"output_type": "stream", "name": "stdout", "text": "c\n"}));
        assert_eq!(all, vec![json!({"output_type": "stream", "name": "stdout", "text": "a\nbc\n"})]);
        let all = merged(&all, json!({"output_type": "stream", "name": "stderr", "text": "e"}));
        assert_eq!(all.len(), 2);
        let all = merged(&all, json!({"output_type": "execute_result", "data": {"text/plain": "1"}}));
        assert_eq!(all.len(), 3);
    }
}
