//! The Run and Debug view (Ctrl+Shift+D), as VS Code's. Its head: Start Debugging, the configuration to start
//! (picked from launch.json's, the compounds and the ones detected in the project, with Add Configuration… last),
//! the gear that opens launch.json (`debug::launch`), Run Without Debugging; the folder's build configuration (Debug
//! or Release, the old Code Arena's); the chosen configuration's program, why it cannot be debugged, its notes; what
//! in launch.json could not be read. With no launch.json and no session, VS Code's welcome says how to begin.
//!
//! Under it one tree of four sections (`debug::views`): Variables (the chosen frame's scopes, unfolded as asked,
//! each value settable), Watch (expressions kept with the folder, evaluated in the chosen frame), Call Stack (the
//! sessions when there are several, the threads, 20 frames at a time) and Breakpoints (the adapter's exception
//! filters, kept with the folder and sent when a session starts). When the program stops, the thread that stopped
//! and its top frame are chosen and read; an exception is said above the sections. The toolbar is
//! `debug::toolbar`'s. What every part has (`register`, `take`) is said in `ext.rs`; what a view has (`READY`,
//! `view`, `actions`), in `layout.rs`.

use std::collections::BTreeMap;

use floem::reactive::{Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::CursorStyle;
use floem::views::{Decorators, container, dyn_container, empty, h_stack, label, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::debug::launch;
use crate::debug::session::{self, STOPPED};
use crate::debug::views::{self, Frame, Listing, Model, Row, Thread, Var};
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::popup::{self, entry};
use crate::widgets::tip::tooltip;
use crate::widgets::tree::{self, act};
use crate::widgets::{action, bold, button, caps, quick, toast};

/// Whether the view is in the window.
pub const READY: bool = true;

/// What the view's list of configurations is asked with.
const ASKED: &str = "debug-view";
/// The pick's row that adds a configuration.
const ADD: &str = "\u{0}add";

pub const ADD_CONFIGURATION: &str = "debug.addConfiguration";
pub const OPEN_LAUNCH: &str = "workbench.action.debug.configure";
pub const ADD_WATCH: &str = "workbench.debug.viewlet.action.addWatchExpression";
pub const REMOVE_WATCHES: &str = "workbench.debug.viewlet.action.removeAllWatchExpressions";

/// This part's state in a window.
#[derive(Clone, Copy)]
pub struct Run {
    pub model: RwSignal<Model>,
    /// The configurations, as the session last listed them for the view.
    configs: RwSignal<Value>,
    tree: tree::State,
    /// The exception filters as the person set them, by filter.
    chosen: RwSignal<BTreeMap<String, bool>>,
    restored: RwSignal<bool>,
}

impl crate::ext::State for Run {
    fn new(ui: Ui) -> Self {
        Run {
            model: ui.scope.create_rw_signal(Model::default()),
            configs: ui.scope.create_rw_signal(Value::Null),
            tree: tree::State::new(ui),
            chosen: ui.scope.create_rw_signal(BTreeMap::new()),
            restored: ui.scope.create_rw_signal(false),
        }
    }
}

pub fn state(ui: Ui) -> Run {
    ui.state::<Run>()
}

/// The thread chosen in the Call Stack, when the sections are of the session given.
pub fn chosen_thread(ui: Ui, session: &str) -> Option<i64> {
    state(ui).model.with_untracked(|m| m.thread.filter(|_| m.session.as_deref() == Some(session)))
}

/// The session and the frame chosen (the Debug Console and the editor's values are of it).
#[allow(dead_code)] // For the Debug Console and the editor's values, which build on this.
pub fn chosen_frame(ui: Ui) -> Option<(String, i64)> {
    state(ui).model.with_untracked(|m| Some((m.session.clone()?, m.frame?)))
}

/// A request that moved the program on succeeded: what was read of the stop let go.
pub fn resumed(ui: Ui, session: &str) {
    let model = state(ui).model;
    if model.with_untracked(|m| m.session.as_deref() == Some(session)) {
        model.update(Model::resumed);
    }
}

/// What is kept with the folder's view state (`Ui::view_state`): the watches and the exception filters chosen.
pub fn kept(ui: Ui) -> Value {
    let me = state(ui);
    json!({"watch": me.model.with_untracked(|m| m.watch.clone()), "exceptions": me.chosen.get_untracked()})
}

fn keep(ui: Ui, send: &Send) {
    if ui.loaded.get_untracked() {
        send(json!({"type": "keep_view_state", "state": ui.view_state()}));
    }
}

fn restore(ui: Ui, v: &Value) {
    let me = state(ui);
    if me.restored.get_untracked() || !v.is_object() {
        return;
    }
    me.restored.set(true);
    let watch: Vec<String> =
        v["watch"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    me.model.update(|m| m.watch = watch);
    let chosen: BTreeMap<String, bool> = v["exceptions"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_bool()?)))
        .collect();
    me.chosen.set(chosen);
}

// The adapter's answers, asked for and kept. Each answer is dropped when the program moved on since it was asked.

fn current(ui: Ui, generation: u64) -> bool {
    state(ui).model.with_untracked(|m| m.generation == generation)
}

/// The program stopped (`event`: its stopped event, which comes before the session's state says so), or the
/// session in focus changed: its threads, the thread that stopped and its top frame read again.
fn refresh(ui: Ui, send: &Send, event: bool) {
    let Some(s) = session::focused(ui) else { return };
    let me = state(ui);
    let body = s.stopped.get_untracked().filter(|_| event || s.state.get_untracked() == STOPPED);
    let filters = views::filters_of(&s.capabilities.get_untracked(), &me.chosen.get_untracked());
    let mut generation = 0;
    let id = s.id.clone();
    me.model.update(|m| {
        if m.session.as_deref() != Some(id.as_str()) {
            m.threads.clear();
            m.thread = None;
        }
        m.resumed();
        m.session = Some(id.clone());
        m.sessions = sessions_now(ui);
        m.stopped = body.as_ref().and_then(|b| Some((b["threadId"].as_i64()?, views::paused_on(b))));
        m.all_stopped = body.as_ref().is_some_and(|b| b["allThreadsStopped"] == true);
        if !filters.is_empty() {
            m.filters = filters;
        }
        generation = m.generation;
    });
    let Some(body) = body else { return };
    if body["reason"] == "exception" {
        exception(ui, send, &s, &body, generation);
    }
    session::request(ui, send, &id.clone(), "threads", json!({}), move |ui, send, r| {
        if !current(ui, generation) {
            return;
        }
        let threads: Vec<Thread> = r["body"]["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| Thread { id: t["id"].as_i64().unwrap_or(0), name: t["name"].as_str().unwrap_or("").into() })
            .collect();
        let mut pick = None;
        state(ui).model.update(|m| {
            let stopped = m.stopped.as_ref().map(|(t, _)| *t);
            let had = m.thread.filter(|t| threads.iter().any(|x| x.id == *t));
            pick = stopped.or(had).or(threads.first().map(|t| t.id));
            m.threads = threads;
            m.thread = pick;
        });
        if let Some(thread) = pick {
            frames(ui, send, &id, thread, 0, generation, true);
        }
    });
}

/// The exception the program stopped on: the adapter's words for it, else the stop's.
fn exception(ui: Ui, send: &Send, s: &session::Session, body: &Value, generation: u64) {
    let said = views::Exception {
        id: body["text"].as_str().unwrap_or("").into(),
        description: body["description"].as_str().unwrap_or("").into(),
    };
    state(ui).model.update(|m| m.exception = Some(said));
    let (Some(thread), true) =
        (body["threadId"].as_i64(), s.capabilities.with_untracked(|c| c["supportsExceptionInfoRequest"] == true))
    else {
        return;
    };
    session::request(ui, send, &s.id, "exceptionInfo", json!({"threadId": thread}), move |ui, _, r| {
        if r["success"] != true || !current(ui, generation) {
            return;
        }
        let b = &r["body"];
        let e = views::Exception {
            id: b["exceptionId"].as_str().unwrap_or("").into(),
            description: b["description"].as_str().unwrap_or("").into(),
        };
        state(ui).model.update(|m| m.exception = Some(e));
    });
}

/// A page of a thread's frames read; the first page's first frame chosen when `choose`.
fn frames(ui: Ui, send: &Send, id: &str, thread: i64, from: usize, generation: u64, choose: bool) {
    let args = json!({"threadId": thread, "startFrame": from, "levels": views::PAGE});
    session::request(ui, send, id, "stackTrace", args, move |ui, send, r| {
        if !current(ui, generation) || r["success"] != true {
            return;
        }
        let mut first = None;
        state(ui).model.update(|m| {
            let f = m.frames.entry(thread).or_default();
            f.add(&r["body"]);
            first = f.first().cloned();
        });
        if choose && let Some(f) = first {
            choose_frame(ui, send, thread, &f, false);
        }
    });
}

/// A frame chosen: shown in the editor when `reveal`, its scopes and the watches read in it.
fn choose_frame(ui: Ui, send: &Send, thread: i64, f: &Frame, reveal: bool) {
    let me = state(ui);
    let Some(id) = me.model.with_untracked(|m| m.session.clone()) else { return };
    let frame = f.id;
    me.model.update(|m| {
        m.thread = Some(thread);
        m.frame = Some(frame);
    });
    // A frame row lit in the Call Stack follows the frame chosen (the top one after a step), as VS Code's does.
    let row = format!("f:{frame}");
    if me.tree.sel.with_untracked(|s| s.focus.as_deref().is_some_and(|f| f.starts_with("f:") && f != row)) {
        me.tree.sel.set(tree::Sel::one(&row));
    }
    if reveal && let Some(path) = &f.path {
        session::open_source(ui, send, &id, path, f.line.max(1) as usize);
        // The editor draws it green and reads its values for the hover and the inline values.
        let chosen = crate::debug::editor::Frame {
            session: id.clone(),
            thread,
            id: frame,
            path: crate::debug::editor::window_path(ui, path),
            line: f.line.saturating_sub(1) as usize,
        };
        crate::debug::editor::choose_frame(ui, send, Some(chosen));
    }
    if reveal {
        // The Debug Console evaluates in the frame the person chose.
        crate::debug_console::choose_frame(ui, &id, Some(frame));
    }
    let generation = me.model.with_untracked(|m| m.generation);
    session::request(ui, send, &id.clone(), "scopes", json!({"frameId": frame}), move |ui, send, r| {
        if !current(ui, generation) || state(ui).model.with_untracked(|m| m.frame != Some(frame)) {
            return;
        }
        let scopes: Vec<Var> = r["body"]["scopes"].as_array().into_iter().flatten().map(Var::of_scope).collect();
        let mut open = Vec::new();
        state(ui).model.update(|m| {
            m.scopes = scopes;
            m.kids.clear();
            for (key, s) in views::ids_of("v", &m.scopes).into_iter().zip(&m.scopes) {
                if s.reference > 0 && m.var_open(&key) {
                    open.push((key, s.reference));
                }
            }
        });
        for (key, reference) in open {
            variables(ui, send, &id, key, reference, generation);
        }
    });
    watches(ui, send);
}

/// A row's children read, and theirs that are unfolded.
fn variables(ui: Ui, send: &Send, id: &str, key: String, reference: i64, generation: u64) {
    let sid = id.to_string();
    session::request(ui, send, id, "variables", json!({"variablesReference": reference}), move |ui, send, r| {
        if !current(ui, generation) {
            return;
        }
        let vars: Vec<Var> = r["body"]["variables"].as_array().into_iter().flatten().map(Var::of).collect();
        let mut open = Vec::new();
        state(ui).model.update(|m| {
            for (cid, v) in views::ids_of(&key, &vars).into_iter().zip(&vars) {
                if v.reference > 0 && m.var_open(&cid) {
                    open.push((cid, v.reference));
                }
            }
            m.kids.insert(key, vars);
        });
        for (cid, reference) in open {
            variables(ui, send, &sid, cid, reference, generation);
        }
    });
}

/// Every watch evaluated in the frame chosen.
fn watches(ui: Ui, send: &Send) {
    let n = state(ui).model.with_untracked(|m| m.watch.len());
    for i in 0..n {
        watch(ui, send, i);
    }
}

fn watch(ui: Ui, send: &Send, i: usize) {
    let me = state(ui);
    let Some((id, frame, expression, generation)) =
        me.model.with_untracked(|m| Some((m.session.clone()?, m.frame?, m.watch.get(i)?.clone(), m.generation)))
    else {
        return;
    };
    let args = json!({"expression": expression, "frameId": frame, "context": "watch"});
    session::request(ui, send, &id.clone(), "evaluate", args, move |ui, send, r| {
        if !current(ui, generation) || state(ui).model.with_untracked(|m| m.watch.get(i) != Some(&expression)) {
            return;
        }
        let v = Var::of_eval(&expression, r);
        let key = format!("w:{i}");
        let open = v.reference > 0 && state(ui).model.with_untracked(|m| m.is_open(&key, false));
        let reference = v.reference;
        state(ui).model.update(|m| {
            m.kids.remove(&key);
            m.watched.insert(i, v);
        });
        if open {
            variables(ui, send, &id, key, reference, generation);
        }
    });
}

/// The sessions running now, by id, name and state.
fn sessions_now(ui: Ui) -> Vec<(String, String, String)> {
    session::state(ui).sessions.with_untracked(|all| {
        all.iter().filter(|s| !s.ended()).map(|s| (s.id.clone(), s.name.clone(), s.state.get_untracked())).collect()
    })
}

/// The exception filters of the session in focus, as its adapter says them (once it is initialized, before it
/// stops), each on as chosen. They stay listed once the session ends.
fn filters_now(ui: Ui) {
    let Some(s) = session::focused(ui) else { return };
    let filters = views::filters_of(&s.capabilities.get_untracked(), &state(ui).chosen.get_untracked());
    let model = state(ui).model;
    if !filters.is_empty() && model.with_untracked(|m| m.filters != filters) {
        model.update(|m| m.filters = filters);
    }
}

/// The sessions' list followed: the sections let go when none is left.
fn sync(ui: Ui) {
    filters_now(ui);
    let now = sessions_now(ui);
    let model = state(ui).model;
    if now.is_empty() {
        if model.with_untracked(|m| m.session.is_some() || !m.sessions.is_empty()) {
            model.update(Model::ended);
        }
        return;
    }
    let focused = session::focused(ui).map(|s| s.id);
    if model.with_untracked(|m| m.sessions == now && m.session == focused) {
        return;
    }
    model.update(|m| {
        m.sessions = now;
        if m.session != focused {
            m.resumed();
            m.threads.clear();
            m.thread = None;
            m.session = focused;
        }
    });
}

// What the rows do.

fn toggle(ui: Ui, send: &Send, id: &str) {
    let me = state(ui);
    if id.starts_with("s:") {
        return me.model.update(|m| m.toggle(id, true));
    }
    if let Some(t) = id.strip_prefix("t:").and_then(|t| t.parse::<i64>().ok()) {
        let mut load = None;
        me.model.update(|m| {
            let first = m.stopped.as_ref().is_some_and(|(s, _)| *s == t);
            m.toggle(id, first);
            if m.is_open(id, first) && !m.frames.contains_key(&t) && m.session.is_some() && m.stopped.is_some() {
                load = Some((m.session.clone().unwrap_or_default(), m.generation));
            }
        });
        if let Some((sid, generation)) = load {
            frames(ui, send, &sid, t, 0, generation, false);
        }
        return;
    }
    if id.starts_with("v") || id.starts_with("w:") {
        let mut load = None;
        me.model.update(|m| {
            let first = m.first_scope().as_deref() == Some(id);
            m.toggle(id, first);
            let var = m.var(id).filter(|v| v.reference > 0);
            if let (Some(v), Some(sid)) = (var, m.session.clone())
                && m.var_open(id)
                && !m.kids.contains_key(id)
            {
                load = Some((sid, v.reference, m.generation));
            }
        });
        if let Some((sid, reference, generation)) = load {
            variables(ui, send, &sid, id.to_string(), reference, generation);
        }
    }
}

fn open(ui: Ui, send: &Send, id: &str) {
    let me = state(ui);
    if let Some(f) = id.strip_prefix("f:").and_then(|f| f.parse::<i64>().ok()) {
        let found = me.model.with_untracked(|m| {
            m.frames.iter().find_map(|(t, fs)| fs.list.iter().find(|x| x.id == f).map(|x| (*t, x.clone())))
        });
        if let Some((thread, frame)) = found.filter(|(_, f)| !f.label) {
            choose_frame(ui, send, thread, &frame, true);
        }
    } else if let Some(t) = id.strip_prefix("more:").and_then(|t| t.parse::<i64>().ok()) {
        let at = me
            .model
            .with_untracked(|m| Some((m.session.clone()?, m.frames.get(&t).map_or(0, |f| f.list.len()), m.generation)));
        if let Some((sid, from, generation)) = at {
            frames(ui, send, &sid, t, from, generation, false);
        }
    } else if let Some(sid) = id.strip_prefix("p:") {
        let d = session::state(ui);
        if d.focused.with_untracked(|f| f.as_deref() != Some(sid)) {
            d.focused.set(Some(sid.to_string()));
        }
        refresh(ui, send, false);
    } else if let Some(filter) = id.strip_prefix("x:") {
        toggle_filter(ui, send, filter);
    }
}

/// An exception filter turned on or off: kept, and sent to every session that has it.
fn toggle_filter(ui: Ui, send: &Send, filter: &str) {
    let me = state(ui);
    let on = !me.model.with_untracked(|m| m.filters.iter().any(|f| f.id == filter && f.on));
    me.chosen.update(|c| {
        c.insert(filter.to_string(), on);
    });
    me.model.update(|m| {
        for f in m.filters.iter_mut().filter(|f| f.id == filter) {
            f.on = on;
        }
    });
    let chosen = me.chosen.get_untracked();
    for s in session::state(ui).sessions.get_untracked().into_iter().filter(|s| !s.ended()) {
        if let Some(args) = exception_args(&s.capabilities.get_untracked(), &chosen) {
            session::request(ui, send, &s.id, "setExceptionBreakpoints", args, |_, _, _| {});
        }
    }
    keep(ui, send);
}

/// The `setExceptionBreakpoints` of an adapter's filters as chosen; none for an adapter without filters.
pub fn exception_args(caps: &Value, chosen: &BTreeMap<String, bool>) -> Option<Value> {
    let filters = views::filters_of(caps, chosen);
    if filters.is_empty() {
        return None;
    }
    let on: Vec<&str> = filters.iter().filter(|f| f.on).map(|f| f.id.as_str()).collect();
    Some(json!({"filters": on}))
}

/// A watch added (none) or its expression changed; an empty one takes it away.
fn edit_watch(ui: Ui, send: &Send, i: Option<usize>) {
    let now = i.and_then(|i| state(ui).model.with_untracked(|m| m.watch.get(i).cloned())).unwrap_or_default();
    let send = send.clone();
    quick::input("Expression to watch").placeholder("Expression to watch").value(&now).open(ui, move |text| {
        let Some(text) = text.map(|t| t.trim().to_string()) else { return };
        let me = state(ui);
        let mut at = None;
        me.model.update(|m| {
            match i {
                Some(i) if text.is_empty() => {
                    if i < m.watch.len() {
                        m.watch.remove(i);
                    }
                }
                Some(i) if i < m.watch.len() => {
                    m.watch[i] = text;
                    at = Some(i);
                }
                _ if !text.is_empty() => {
                    m.watch.push(text);
                    at = Some(m.watch.len() - 1);
                }
                _ => {}
            }
            m.watched.clear();
            m.kids.retain(|k, _| !k.starts_with("w:"));
        });
        if at.is_some() {
            me.model.update(|m| {
                m.folded.remove("s:watch");
            });
        }
        watches(ui, &send);
        keep(ui, &send);
    });
}

fn remove_watch(ui: Ui, send: &Send, i: Option<usize>) {
    state(ui).model.update(|m| {
        match i {
            Some(i) if i < m.watch.len() => {
                m.watch.remove(i);
            }
            Some(_) => {}
            None => m.watch.clear(),
        }
        m.watched.clear();
        m.kids.retain(|k, _| !k.starts_with("w:"));
    });
    watches(ui, send);
    keep(ui, send);
}

/// Set Value: the variable's new value asked, and set by the adapter (setVariable, else setExpression).
fn set_value(ui: Ui, send: &Send, id: &str) {
    let me = state(ui);
    let found = me.model.with_untracked(|m| {
        let var = m.var(id)?;
        let parent = id.rsplit_once(views::SEP).and_then(|(p, _)| m.var(p));
        Some((m.session.clone()?, m.frame?, var, parent))
    });
    let Some((sid, frame, var, parent)) = found else { return };
    let Some(s) = session::find(ui, &sid) else { return };
    let caps = s.capabilities.get_untracked();
    let by_variable = caps["supportsSetVariable"] == true && parent.as_ref().is_some_and(|p| p.reference > 0);
    let by_expression = caps["supportsSetExpression"] == true && var.evaluate.is_some();
    if !by_variable && !by_expression {
        toast::info(ui, "The debugger cannot set this value.");
        return;
    }
    let send = send.clone();
    quick::input("Set Value").prompt(&format!("The new value of '{}'", var.name)).value(&var.value).open(
        ui,
        move |text| {
            let Some(value) = text else { return };
            let (command, args) = if by_variable {
                let reference = parent.map_or(0, |p| p.reference);
                ("setVariable", json!({"variablesReference": reference, "name": var.name, "value": value}))
            } else {
                ("setExpression", json!({"expression": var.evaluate, "value": value, "frameId": frame}))
            };
            session::request(ui, &send, &sid, command, args, move |ui, send, r| {
                if r["success"] != true {
                    let why = r["body"]["error"]["format"].as_str().or(r["message"].as_str()).unwrap_or("it failed");
                    toast::error(ui, &format!("Could not set the value: {why}"));
                    return;
                }
                // What else the value changed is read again.
                let at = state(ui).model.with_untracked(|m| {
                    let t = m.thread?;
                    m.frames.get(&t)?.list.iter().find(|f| Some(f.id) == m.frame).cloned().map(|f| (t, f))
                });
                if let Some((t, f)) = at {
                    choose_frame(ui, send, t, &f, false);
                }
            });
        },
    );
}

/// A thread's frames as Copy Call Stack gives them, one a line, as VS Code's: the frame's name, then its source and
/// line in brackets (the labels between frames left out).
pub fn call_stack_text(frames: &[Frame]) -> String {
    frames
        .iter()
        .filter(|f| !f.label)
        .map(|f| {
            let source = f.path.clone().unwrap_or_else(|| f.source.clone());
            if source.is_empty() { f.name.clone() } else { format!("{} ({source}:{})", f.name, f.line) }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A frame asked to run again from its start (the adapter stops at it again, which reads the stack anew).
fn restart_frame(ui: Ui, send: &Send, frame: i64) {
    let Some(sid) = state(ui).model.with_untracked(|m| m.session.clone()) else { return };
    session::request(ui, send, &sid, "restartFrame", json!({"frameId": frame}), move |ui, _, r| {
        if r["success"] != true {
            let why = r["body"]["error"]["format"].as_str().or(r["message"].as_str()).unwrap_or("it failed");
            toast::error(ui, &format!("Could not restart the frame: {why}"));
        }
    });
}

/// Whether the session in focus can restart a frame.
fn restarts_frames(ui: Ui) -> bool {
    let sid = state(ui).model.with_untracked(|m| m.session.clone());
    sid.and_then(|sid| session::find(ui, &sid))
        .is_some_and(|s| s.capabilities.with_untracked(|c| c["supportsRestartFrame"] == true))
}

/// A row's menu, as VS Code's: a variable's Set Value, Copy Value, Copy as Expression and Add to Watch; a watch's
/// Add, Edit and Remove Expression and Remove All Expressions; a frame's Restart Frame and Copy Call Stack, a
/// thread's Copy Call Stack; a section's header, its title's actions.
pub fn menu_items(ui: Ui, send: &Send, id: Option<&str>) -> Vec<popup::Item> {
    let rows = state(ui).model.with_untracked(|m| id.map(|id| (id.to_string(), m.var(id))));
    let s = send.clone();
    let mut items: Vec<popup::Item> = Vec::new();
    let me = state(ui);
    let stack_of = move |thread: i64| me.model.with_untracked(|m| m.frames.get(&thread).map(|f| f.list.clone()));
    match rows {
        Some((id, Some(var))) if id.starts_with('v') || id.contains(views::SEP) => {
            let (a, b, c) = (send.clone(), id.clone(), var.clone());
            items.push(popup::Item::Entry(entry("Set Value", move || set_value(ui, &a, &b))));
            items.push(popup::Item::Entry(entry("Copy Value", move || popup::copy(ui, c.value.clone()))));
            if let Some(e) = var.evaluate.clone() {
                let e2 = e.clone();
                items.push(popup::Item::Entry(entry("Copy as Expression", move || popup::copy(ui, e.clone()))));
                items.push(popup::Item::Entry(entry("Add to Watch", move || {
                    state(ui).model.update(|m| m.watch.push(e2.clone()));
                    watches(ui, &s);
                    keep(ui, &s);
                })));
            }
        }
        Some((id, _)) if id.starts_with("w:") => {
            let i = id[2..].parse::<usize>().ok();
            let (a, b, c) = (send.clone(), send.clone(), send.clone());
            items.push(popup::Item::Entry(entry("Add Expression", move || edit_watch(ui, &a, None))));
            items.push(popup::Item::Entry(entry("Edit Expression", move || edit_watch(ui, &b, i))));
            items.push(popup::Item::Entry(entry("Remove Expression", move || remove_watch(ui, &c, i))));
            items.push(popup::line());
            items.push(popup::Item::Entry(entry("Remove All Expressions", move || remove_watch(ui, &s, None))));
        }
        Some((id, _)) if id.starts_with("f:") => {
            let Some(frame) = id[2..].parse::<i64>().ok() else { return items };
            let thread = me.model.with_untracked(|m| {
                m.frames.iter().find_map(|(t, fs)| fs.list.iter().any(|f| f.id == frame).then_some(*t))
            });
            let restart = entry("Restart Frame", move || restart_frame(ui, &s, frame)).enabled(restarts_frames(ui));
            let text = thread.and_then(stack_of).map(|f| call_stack_text(&f)).unwrap_or_default();
            items.push(restart.into());
            items.push(popup::line());
            items.push(entry("Copy Call Stack", move || popup::copy(ui, text.clone())).into());
        }
        Some((id, _)) if id.starts_with("t:") => {
            let text = id[2..].parse::<i64>().ok().and_then(stack_of).map(|f| call_stack_text(&f));
            let copy = entry("Copy Call Stack", {
                let text = text.clone().unwrap_or_default();
                move || popup::copy(ui, text.clone())
            });
            items.push(copy.enabled(text.is_some()).into());
        }
        // The Breakpoints' filters, their header, and the empty part under them (VS Code's view of them is last).
        Some((id, _)) if id.starts_with("x:") || id == "s:breakpoints" => items.extend(breakpoints_menu(ui, send)),
        None => items.extend(breakpoints_menu(ui, send)),
        // A section's header: the actions its title has while the pointer is on it.
        Some((id, _)) if id.starts_with("s:") => {
            for a in section_actions(ui, send, &id) {
                let run = a.run.clone();
                items.push(entry(&a.tip, move || run()).into());
            }
        }
        _ => {}
    }
    items
}

/// The Breakpoints' menu, as VS Code's: every breakpoint enabled, disabled or removed, each offered while it would
/// change one.
fn breakpoints_menu(ui: Ui, send: &Send) -> Vec<popup::Item> {
    use crate::debug::editor as marks;
    let (on, off) =
        marks::state(ui).list.with_untracked(|l| (l.iter().any(|b| b.enabled), l.iter().any(|b| !b.enabled)));
    let (a, b, c) = (send.clone(), send.clone(), send.clone());
    vec![
        entry("Enable All Breakpoints", move || marks::set_all_enabled(ui, &a, true)).enabled(off).into(),
        entry("Disable All Breakpoints", move || marks::set_all_enabled(ui, &b, false)).enabled(on).into(),
        entry("Remove All Breakpoints", move || marks::remove_all(ui, &c)).enabled(on || off).into(),
    ]
}

/// A row's menu opened (none: the row has no menu).
fn menu(ui: Ui, send: &Send, id: Option<&str>, at: popup::At) {
    popup::open(ui, at, menu_items(ui, send, id));
}

// The view.

/// The view's own content: the head, the exception, the sections.
pub fn view(ui: Ui, send: Send) -> AnyView {
    send(json!({"type": "run_configs", "asked": ASKED}));
    let t = ui.colors;
    let me = state(ui);
    let listing: Memo<Listing> = create_memo(move |_| me.model.with(views::listing));
    let content = move |node: &tree::Node| {
        let row = listing.with_untracked(|l| l.rows.get(&node.id).cloned());
        row.map_or_else(|| empty().into_any(), |r| row_view(ui, r))
    };
    let (s1, s2, s3, s4) = (send.clone(), send.clone(), send.clone(), send.clone());
    let sections = tree::tree(ui, me.tree, move || listing.with(|l| l.nodes.clone()))
        .content(content)
        .actions(move |node| section_actions(ui, &s1, &node.id))
        .on_toggle(move |id| toggle(ui, &s2, id))
        .on_open(move |id| open(ui, &s3, id))
        .on_menu(move |id, at| menu(ui, &s4, id, at))
        .on_key({
            let send = send.clone();
            move |key, _| {
                use floem::keyboard::{Key, NamedKey};
                let Some(id) = me.tree.sel.with_untracked(|s| s.focus.clone()) else { return false };
                match key {
                    Key::Named(NamedKey::F2) if id.starts_with("w:") && !id.contains(views::SEP) => {
                        edit_watch(ui, &send, id[2..].parse().ok());
                        true
                    }
                    Key::Named(NamedKey::F2) if id.starts_with('v') || id.contains(views::SEP) => {
                        set_value(ui, &send, &id);
                        true
                    }
                    Key::Named(NamedKey::Delete) if id.starts_with("w:") && !id.contains(views::SEP) => {
                        remove_watch(ui, &send, id[2..].parse().ok());
                        true
                    }
                    _ => false,
                }
            }
        })
        .view()
        .style(|s| s.width_full().flex_grow(1.0_f32).min_height(0.0));
    v_stack((
        head(ui, send.clone()),
        crate::debug::toolbar::docked(ui, send).style(|s| s.padding_horiz(12.0)),
        alert(ui),
        sections,
    ))
    .style(move |s| s.size_full().flex_col().color(t.get().fg))
    .into_any()
}

/// The actions of a section's header, drawn while the pointer is on it.
fn section_actions(ui: Ui, send: &Send, id: &str) -> Vec<tree::Action> {
    let me = state(ui);
    let collapse = move |prefix: &'static str| {
        act("collapse-all", "Collapse All", move || {
            me.model.update(|m| {
                m.open.retain(|o| !o.starts_with(prefix));
                if let Some(first) = m.first_scope().filter(|_| prefix == "v") {
                    m.folded.insert(first);
                }
            })
        })
    };
    match id {
        "s:variables" => vec![collapse("v")],
        "s:watch" => {
            let (a, b) = (send.clone(), send.clone());
            vec![
                act("add", "Add Expression", move || edit_watch(ui, &a, None)),
                collapse("w:"),
                act("close-all", "Remove All Expressions", move || remove_watch(ui, &b, None)),
            ]
        }
        "s:stack" => vec![collapse("t:")],
        // Always there, as the Watch's Remove All Expressions (a row's actions are made once, with the row).
        "s:breakpoints" => {
            let send = send.clone();
            vec![act("close-all", "Remove All Breakpoints", move || crate::debug::editor::remove_all(ui, &send))]
        }
        _ => Vec::new(),
    }
}

/// A value's colour, as VS Code's debug tokens: a string, a number, true or false, an error, else a value.
fn value_colour(c: &crate::colors::Colors, v: &Var) -> floem::peniko::Color {
    let s = v.value.trim();
    if v.error {
        c.debug_error
    } else if s.starts_with('"') || s.starts_with('\'') {
        c.debug_string
    } else if s.parse::<f64>().is_ok() || s.starts_with("0x") {
        c.debug_number
    } else if s == "true" || s == "false" {
        c.debug_boolean
    } else {
        c.debug_value
    }
}

/// A name and its value, as VS Code's variables and watches show them.
fn named(ui: Ui, name: String, value: Option<Var>, scope: bool) -> AnyView {
    let t = ui.colors;
    let shown = value.as_ref().map(|v| v.value.replace('\n', " ")).unwrap_or_default();
    let tip =
        value.as_ref().map(|v| if v.kind.is_empty() { v.value.clone() } else { format!("{}: {}", v.kind, v.value) });
    let has = value.is_some() && !scope;
    let v2 = value.clone().unwrap_or_default();
    let row = h_stack((
        label(move || name.clone()).style(move |s| {
            let c = t.get();
            s.color(if scope { c.fg } else { c.debug_name }).flex_shrink(0.0_f32)
        }),
        label(|| ": ").style(move |s| s.apply_if(!has, |s| s.hide())),
        label(move || shown.clone()).style(move |s| {
            let c = t.get();
            s.color(value_colour(&c, &v2)).text_ellipsis().min_width(0.0).apply_if(!has, |s| s.hide())
        }),
    ))
    .style(|s| s.items_center().min_width(0.0));
    match tip {
        Some(tip) if has => tooltip(row, move || {
            let tip = tip.clone();
            label(move || tip.clone())
        })
        .into_any(),
        _ => row.into_any(),
    }
}

/// A small label at a row's right (a thread's state, a frame's place), as VS Code's.
fn badge(ui: Ui, text: String, boxed: bool) -> impl IntoView {
    let t = ui.colors;
    label(move || text.clone()).style(move |s| {
        let c = t.get();
        let s = s.margin_left(8.0).flex_shrink(0.0_f32).font_size(11.0);
        if boxed {
            caps(s)
                .padding_horiz(6.0)
                .border_radius(crate::widgets::look::R_SM)
                .background(c.debug_state_bg)
                .color(c.debug_state_fg)
        } else {
            s.color(c.desc)
        }
    })
}

fn spacer() -> impl IntoView {
    empty().style(|s| s.flex_grow(1.0_f32))
}

/// What a row of the sections shows.
fn row_view(ui: Ui, row: Row) -> AnyView {
    let t = ui.colors;
    match row {
        Row::Section { title, .. } => {
            label(move || title.to_uppercase()).style(move |s| bold(caps(s)).color(t.get().section_fg)).into_any()
        }
        Row::Var(v) => {
            let scope = v.value.is_empty() && v.reference > 0;
            named(ui, v.name.clone(), Some(v), scope)
        }
        Row::Watch { expression, value, .. } => named(ui, expression, value, false),
        Row::Session { name, state, focused, .. } => h_stack((
            icon("debug-alt-small", 14.0).style(move |s| s.margin_right(4.0).color(t.get().icon)),
            label(move || name.clone()).style(move |s| s.apply_if(focused, bold).text_ellipsis().min_width(0.0)),
            spacer(),
            badge(ui, if state == STOPPED { "Paused".into() } else { "Running".into() }, true),
        ))
        .style(|s| s.items_center().width_full().padding_right(8.0))
        .into_any(),
        Row::Thread { name, state, .. } => h_stack((
            label(move || name.clone()).style(|s| s.text_ellipsis().min_width(0.0)),
            spacer(),
            badge(ui, state, true),
        ))
        .style(|s| s.items_center().width_full().padding_right(8.0))
        .into_any(),
        Row::Frame { frame, chosen } => {
            let place = if frame.source.is_empty() {
                String::new()
            } else if frame.column > 0 {
                format!("{}  {}:{}", frame.source, frame.line, frame.column)
            } else {
                format!("{}  {}", frame.source, frame.line)
            };
            let (name, subtle, label_row) = (frame.name.clone(), frame.subtle, frame.label);
            h_stack((
                icon("debug-stackframe", 14.0)
                    .style(move |s| s.margin_right(4.0).color(t.get().debug_step).apply_if(!chosen, |s| s.hide())),
                label(move || name.clone()).style(move |s| {
                    let c = t.get();
                    s.text_ellipsis()
                        .min_width(0.0)
                        .color(if subtle || label_row { c.desc } else { c.fg })
                        .apply_if(label_row, |s| s.font_style(floem::text::Style::Italic))
                }),
                spacer(),
                badge(ui, place, false),
            ))
            .style(|s| s.items_center().width_full().padding_right(8.0))
            .into_any()
        }
        Row::More { .. } => label(|| "Load More Stack Frames")
            .style(move |s| s.color(t.get().link).cursor(CursorStyle::Pointer))
            .into_any(),
        Row::Filter(f) => {
            let on = f.on;
            let (words, tip) = (f.label.clone(), f.description.clone());
            let check = container(icon("check", 12.0).style(move |s| s.apply_if(!on, |s| s.hide()))).style(move |s| {
                let c = t.get();
                s.width(16.0)
                    .height(16.0)
                    .items_center()
                    .justify_center()
                    .margin_right(6.0)
                    .border(1.0)
                    .border_radius(crate::widgets::look::R_SM)
                    .border_color(c.checkbox_border)
                    .background(c.checkbox_bg)
                    .color(c.checkbox_fg)
            });
            let row = h_stack((check, label(move || words.clone()))).style(|s| s.items_center());
            if tip.is_empty() {
                row.into_any()
            } else {
                tooltip(row, move || {
                    let tip = tip.clone();
                    label(move || tip.clone())
                })
                .into_any()
            }
        }
    }
}

/// The exception the program stopped on, said above the sections.
fn alert(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let said = create_memo(move |_| state(ui).model.with(|m| m.exception.clone()));
    dyn_container(
        move || said.get(),
        move |e| match e {
            None => empty().into_any(),
            Some(e) => {
                let title = if e.id.is_empty() {
                    "Exception has occurred.".to_string()
                } else {
                    format!("Exception has occurred: {}", e.id)
                };
                v_stack((
                    label(move || title.clone()).style(bold),
                    label(move || e.description.clone()).style(|s| s.min_width(0.0)),
                ))
                .style(move |s| {
                    let c = t.get();
                    s.margin_horiz(12.0)
                        .margin_vert(6.0)
                        .padding(6.0)
                        .gap(2.0)
                        .border_left(3.0)
                        .border_color(c.debug_exception_bg)
                        .background(crate::widgets::mix(c.debug_exception_bg, c.side_bg, 0.75))
                        .color(c.fg)
                })
                .into_any()
            }
        },
    )
}

/// The head: the configuration to start and what it is, or the welcome.
fn head(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let me = state(ui);
    let selected = session::state(ui).selected;
    let configs = me.configs;
    let has_launch = create_memo(move |_| {
        configs.with(|c| c["configurations"].as_array().is_some_and(|a| a.iter().any(|c| c["source"] == "launch")))
            || configs.with(|c| c["compounds"].as_array().is_some_and(|a| !a.is_empty()))
    });
    let debugging = crate::debug::toolbar::now(ui);
    let welcome = create_memo(move |_| !has_launch.get() && debugging.with(Option::is_none));
    // The configuration F5 starts, and what the list says of it.
    let chosen = create_memo(move |_| {
        let name = selected.get().or_else(|| configs.with(session::first_of));
        let info = configs.with(|c| {
            c["configurations"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["name"].as_str() == name.as_deref()))
                .cloned()
                .unwrap_or(Value::Null)
        });
        (name, info)
    });
    let (a, b, c, d, e, f) = (send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone());
    let play = tooltip(
        container(icon("debug-start", 16.0))
            .on_click_stop(move |_| {
                let name = chosen.with_untracked(|(n, _)| n.clone());
                session::start(ui, &a, name.as_deref());
            })
            .style(move |s| {
                let c = t.get();
                s.width(crate::widgets::look::H_MD)
                    .height(crate::widgets::look::H_MD)
                    .items_center()
                    .justify_center()
                    .border_radius(crate::widgets::look::R_MD)
                    .color(c.debug_start)
                    .cursor(CursorStyle::Pointer)
                    .hover(|s| s.background(c.toolbar_hover))
            }),
        || label(|| "Start Debugging (F5)"),
    );
    let pick = h_stack((
        label(move || chosen.with(|(n, _)| n.clone().unwrap_or_else(|| "No Configurations".into())))
            .style(|s| s.text_ellipsis().min_width(0.0).flex_grow(1.0_f32)),
        icon("chevron-down", 14.0),
    ))
    .on_click_stop(move |_| pick_configuration(ui, &b))
    .style(move |s| {
        let c = t.get();
        s.items_center()
            .flex_grow(1.0_f32)
            .min_width(0.0)
            .height(crate::widgets::look::H_MD)
            .padding_horiz(6.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_MD)
            .border_color(c.checkbox_border)
            .background(c.checkbox_bg)
            .color(c.checkbox_fg)
            .cursor(CursorStyle::Pointer)
    });
    let gear = tooltip(action(t, "gear", move || launch::open(ui, &c)), || label(|| "Open 'launch.json'"));
    let plain = tooltip(
        action(t, "run-all", move || {
            if let Some(name) = chosen.with_untracked(|(n, _)| n.clone()) {
                crate::run_plain::start(ui, &d, &name);
            } else {
                crate::commands::run(ui, &d, crate::run_plain::RUN);
            }
        }),
        || label(|| "Run Without Debugging (Ctrl+F5)"),
    );
    let row = h_stack((play, pick, gear, plain)).style(|s| s.items_center().gap(4.0).width_full());
    let build = create_memo(move |_| configs.with(|c| c["build"].as_str().map(String::from)));
    let segment = move |name: &'static str, send: Send| {
        label(move || name)
            .on_click_stop(move |_| {
                if build.get_untracked().as_deref() != Some(name) {
                    send(json!({"type": "build_configuration", "value": name}));
                }
            })
            .style(move |s| {
                let c = t.get();
                let on = build.get().as_deref() == Some(name);
                s.padding_horiz(8.0)
                    .height(crate::widgets::look::H_SM)
                    .items_center()
                    .font_size(12.0)
                    .cursor(CursorStyle::Pointer)
                    .apply_if(on, |s| s.background(c.button_bg).color(c.button_fg))
                    .apply_if(!on, |s| s.color(c.fg).hover(|s| s.background(c.toolbar_hover)))
            })
    };
    let builds = h_stack((
        label(|| "Build").style(move |s| s.color(t.get().desc).font_size(12.0).margin_right(6.0)),
        h_stack((segment("Debug", e.clone()), segment("Release", e))).style(move |s| {
            s.border(1.0).border_radius(crate::widgets::look::R_MD).border_color(t.get().checkbox_border)
        }),
    ))
    .style(move |s| s.items_center().apply_if(build.with(Option::is_none), |s| s.hide()));
    // The chosen configuration's program, why it cannot be debugged, its notes; launch.json's errors.
    let lines = create_memo(move |_| {
        let mut out: Vec<(String, bool)> = Vec::new();
        chosen.with(|(_, info)| {
            let what = [info["type"].as_str(), info["request"].as_str()].into_iter().flatten().collect::<Vec<_>>();
            if let Some(p) = info["program"].as_str() {
                out.push((format!("{} {p}", what.join(" ")).trim().to_string(), false));
            }
            if let Some(why) = info["reason"].as_str() {
                out.push((why.to_string(), true));
            }
            for n in info["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                out.push((n.to_string(), false));
            }
        });
        configs.with(|c| {
            for e in c["errors"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                out.push((e.to_string(), true));
            }
        });
        out
    });
    let said = dyn_container(
        move || lines.get(),
        move |lines| {
            v_stack_from_iter(lines.into_iter().map(|(text, error)| {
                label(move || text.clone()).style(move |s| {
                    let c = t.get();
                    s.font_size(12.0).min_width(0.0).color(if error { c.error } else { c.desc })
                })
            }))
            .style(|s| s.gap(2.0).min_width(0.0))
            .into_any()
        },
    );
    let started = v_stack((row, builds, said))
        .style(move |s| s.gap(6.0).padding_horiz(12.0).padding_vert(8.0).apply_if(welcome.get(), |s| s.hide()));
    let words = |text: &'static str| label(move || text).style(move |s| s.color(t.get().fg).line_height(1.4));
    let g = f.clone();
    let welcomed = v_stack((
        words("Open a file which can be debugged or run."),
        button(t, "Run and Debug", true, move || session::start(ui, &f, None)),
        button(t, "Run Without Debugging", false, move || {
            crate::commands::run(ui, &g, crate::run_plain::RUN);
        }),
        h_stack((
            words("To customize Run and Debug, "),
            label(|| "create a launch.json file")
                .on_click_stop(move |_| launch::open(ui, &send))
                .style(move |s| s.color(t.get().link).cursor(CursorStyle::Pointer)),
            words("."),
        ))
        .style(|s| s.flex_wrap(floem::style::FlexWrap::Wrap)),
    ))
    .style(move |s| s.gap(10.0).padding(12.0).apply_if(!welcome.get(), |s| s.hide()));
    v_stack((started, welcomed)).style(|s| s.width_full())
}

/// The configurations offered, Add Configuration… last; the one picked is the one F5 starts.
fn pick_configuration(ui: Ui, send: &Send) {
    send(json!({"type": "run_configs", "asked": ASKED}));
    let configs = state(ui).configs.get_untracked();
    let mut items = session::picks_of(&configs);
    items.push(quick::item(ADD, "Add Configuration...").icon("add"));
    let now = session::state(ui).selected.get_untracked().or_else(|| session::first_of(&configs)).unwrap_or_default();
    let send = send.clone();
    quick::pick("Select Debug Configuration").items(items).active(&now).open(ui, move |picked| {
        let Some(item) = picked else { return };
        if item.id == ADD {
            return launch::add_configuration(ui, &send);
        }
        let d = session::state(ui);
        if d.selected.with_untracked(|s| s.as_deref() != Some(item.id.as_str())) {
            d.selected.set(Some(item.id));
        }
    });
}

/// The actions in its title (none: its own are in its head).
pub fn actions(_ui: Ui, _send: Send) -> Option<floem::AnyView> {
    None
}

/// What it adds to the window's registries, once at start: the commands of its head and its Watch, the
/// configuration step of the exception filters, and what it hears of the sessions.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    add(command(ADD_CONFIGURATION, "Debug", "Add Configuration...", |ui, send| {
        send(json!({"type": "run_configs", "asked": ASKED}));
        launch::add_configuration(ui, send);
    }));
    add(command(OPEN_LAUNCH, "Debug", "Open 'launch.json'", launch::open));
    add(command(ADD_WATCH, "Debug", "Add Expression", |ui, send| edit_watch(ui, send, None)));
    add(command(REMOVE_WATCHES, "Debug", "Remove All Expressions", |ui, send| remove_watch(ui, send, None)));
    let run = crate::menus::Menu::TitleBar(crate::menus::RUN);
    crate::menus::add(run, crate::menus::item(OPEN_LAUNCH).title("Open Configurations").group("3_config").order(1));
    crate::menus::add(run, crate::menus::item(ADD_CONFIGURATION).group("3_config").order(2));
    session::on_configure(|ui, s| {
        let chosen = state(ui).chosen.get_untracked();
        exception_args(&s.capabilities.get_untracked(), &chosen)
            .map(|args| vec![("setExceptionBreakpoints".to_string(), args)])
            .unwrap_or_default()
    });
    session::on_event(|ui, send, id, msg| {
        let focused = session::focused(ui).is_some_and(|s| s.id == id);
        match msg["event"].as_str().unwrap_or("") {
            "stopped" if focused => refresh(ui, send, true),
            "initialized" | "capabilities" if focused => filters_now(ui),
            "continued" if focused => resumed(ui, id),
            "thread" if focused && state(ui).model.with_untracked(|m| m.frame.is_some()) => {
                let reason = msg["body"]["reason"].as_str().unwrap_or("");
                let thread = msg["body"]["threadId"].as_i64().unwrap_or(0);
                state(ui).model.update(|m| match reason {
                    "exited" => m.threads.retain(|t| t.id != thread),
                    _ if !m.threads.iter().any(|t| t.id == thread) => {
                        m.threads.push(Thread { id: thread, name: format!("Thread {thread}") })
                    }
                    _ => {}
                });
            }
            _ => {}
        }
    });
}

/// The session's messages that are this part's, taken in; none is taken away from the rest.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let me = state(ui);
    match m["type"].as_str().unwrap_or("") {
        "run_configs" => {
            launch::listed(ui, m);
            if m["asked"] == ASKED && me.configs.with_untracked(|c| c != m) {
                me.configs.set(m.clone());
            }
        }
        "build_configuration" => {
            if let Some(b) = m["value"].as_str().filter(|b| me.configs.with_untracked(|c| c["build"] != *b)) {
                me.configs.update(|c| c["build"] = json!(b));
            }
        }
        "saved" if m["path"] == launch::LAUNCH => send(json!({"type": "run_configs", "asked": ASKED})),
        "debug_started" | "debug_sessions" | "debug_stop" => sync(ui),
        "debug_state" => {
            sync(ui);
            let focused = session::focused(ui).is_some_and(|s| m["id"].as_str() == Some(s.id.as_str()));
            if focused && m["state"] == session::RUNNING {
                resumed(ui, m["id"].as_str().unwrap_or(""));
            }
        }
        "state" => restore(ui, &m["view_state"]["debug_view"]),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exception_filters_sent_are_the_defaults_with_the_persons_choices() {
        let caps = json!({"exceptionBreakpointFilters": [
            {"filter": "raised", "label": "Raised"},
            {"filter": "uncaught", "label": "Uncaught", "default": true},
        ]});
        let mut chosen = BTreeMap::new();
        assert_eq!(exception_args(&caps, &chosen), Some(json!({"filters": ["uncaught"]})));
        chosen.insert("raised".to_string(), true);
        chosen.insert("uncaught".to_string(), false);
        assert_eq!(exception_args(&caps, &chosen), Some(json!({"filters": ["raised"]})));
        assert_eq!(exception_args(&json!({}), &chosen), None);
    }

    #[test]
    fn the_watches_and_filters_are_kept_and_restored_once() {
        let ui = Ui::new();
        restore(ui, &json!({"watch": ["a", "b.c"], "exceptions": {"raised": true}}));
        assert_eq!(kept(ui), json!({"watch": ["a", "b.c"], "exceptions": {"raised": true}}));
        restore(ui, &json!({"watch": []}));
        assert_eq!(state(ui).model.with_untracked(|m| m.watch.len()), 2);
    }

    #[test]
    fn a_frames_menu_restarts_it_and_copies_its_threads_call_stack_and_a_headers_has_its_actions() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let mut frames = views::Frames::default();
        frames.add(&json!({"totalFrames": 3, "stackFrames": [
            {"id": 11, "name": "main", "line": 3, "source": {"path": "/src/a.rs"}},
            {"id": 12, "name": "[Async]", "presentationHint": "label"},
            {"id": 13, "name": "start", "line": 9, "source": {"name": "libc.so"}}]}));
        state(ui).model.update(|m| {
            m.session = Some("s1".into());
            m.frames.insert(1, frames);
        });
        // The session is not one this window knows: it cannot be asked to restart a frame.
        let menu = menu_items(ui, &send, Some("f:13"));
        assert_eq!(popup::said(&menu), ["Restart Frame (dimmed)", "-", "Copy Call Stack"]);
        popup::choose(&menu, "Copy Call Stack");
        assert_eq!(popup::copied().as_deref(), Some("main (/src/a.rs:3)\nstart (libc.so:9)"));
        assert_eq!(popup::said(&menu_items(ui, &send, Some("t:1"))), ["Copy Call Stack"]);
        assert_eq!(popup::said(&menu_items(ui, &send, Some("t:2"))), ["Copy Call Stack (dimmed)"]);
        assert_eq!(
            popup::said(&menu_items(ui, &send, Some("s:watch"))),
            ["Add Expression", "Collapse All", "Remove All Expressions"]
        );
        assert_eq!(popup::said(&menu_items(ui, &send, Some("s:stack"))), ["Collapse All"]);
    }

    #[test]
    fn the_breakpoints_menu_enables_disables_and_removes_them_all_on_a_filter_the_header_and_under_them() {
        use crate::debug::editor as marks;
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let all = ["Enable All Breakpoints", "Disable All Breakpoints", "Remove All Breakpoints"];
        let dimmed = |t: &str| format!("{t} (dimmed)");
        // None yet: each is there, dimmed, on a filter, on the header and under them.
        for id in [Some("x:uncaught"), Some("s:breakpoints"), None] {
            assert_eq!(popup::said(&menu_items(ui, &send, id)), all.map(dimmed), "{id:?}");
        }
        let mark = |id: u64, path: &str, line: usize, enabled: bool| marks::Breakpoint {
            id,
            path: path.into(),
            line,
            enabled,
            condition: None,
            hit: None,
            log: None,
        };
        marks::state(ui).list.set(vec![mark(1, "a.rs", 1, true), mark(2, "a.rs", 4, true), mark(3, "b.rs", 2, false)]);
        let menu = menu_items(ui, &send, None);
        assert_eq!(popup::said(&menu), all);
        popup::choose(&menu, "Disable All Breakpoints");
        let enabled = || marks::state(ui).list.with_untracked(|l| l.iter().map(|b| b.enabled).collect::<Vec<_>>());
        assert_eq!(enabled(), [false, false, false]);
        assert_eq!(popup::said(&menu_items(ui, &send, None)), [all[0].to_string(), dimmed(all[1]), all[2].to_string()]);
        popup::choose(&menu_items(ui, &send, Some("x:uncaught")), "Enable All Breakpoints");
        assert_eq!(enabled(), [true, true, true]);
        popup::choose(&menu_items(ui, &send, Some("s:breakpoints")), "Remove All Breakpoints");
        assert!(marks::state(ui).list.with_untracked(Vec::is_empty));
        // The header's action under the pointer.
        let actions = section_actions(ui, &send, "s:breakpoints");
        assert_eq!(actions.iter().map(|a| a.tip.as_str()).collect::<Vec<_>>(), ["Remove All Breakpoints"]);
        marks::state(ui).list.set(vec![mark(4, "c.rs", 0, true)]);
        (actions[0].run)();
        assert!(marks::state(ui).list.with_untracked(Vec::is_empty));
    }
}
