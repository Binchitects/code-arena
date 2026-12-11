//! The Debug Console view, as VS Code's: the focused session's output by its category (the program's standard
//! output, its standard error in the error colour, the adapter's own messages in the warning colour), its escape
//! sequences taken out and its oldest lines dropped past what it keeps; under it, an input whose expression is
//! evaluated in the frame chosen (the Call Stack's, else the top frame of the thread that stopped), the expression
//! and its value said in the console. Up and Down go through what was evaluated before. gdb's own adapter takes a
//! console line as one of its commands, so there an expression is evaluated as an expression and `-exec` runs a gdb
//! command, as with VS Code's C++ adapter.
//!
//! The console opens as a session this window started starts, as `debug.internalConsoleOptions` says; Run and Debug
//! shows as it starts or as the program stops, as `debug.openDebug` says. What every part has (`register`, `take`)
//! is said in `ext.rs`; what a view has (`READY`, `view`, `actions`), in `layout.rs`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, NamedKey};
use floem::peniko::Brush;
use floem::prelude::*;
use floem::reactive::Memo;
use floem::views::{VirtualDirection, VirtualItemSize};
use floem::{AnyView, IntoView, View as _};
use serde_json::{Value, json};

use crate::debug::session::{self, ENDED};
use crate::keymap::{Focus, TakesKeys};
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{MONO_FONT, action, popup, steady_input};

/// Whether the view is in the window.
pub const READY: bool = true;

/// VS Code's command of the view's title.
pub const CLEAR: &str = "workbench.debug.panel.action.clearReplAction";

/// The lines a session's console keeps.
const MOST_LINES: usize = session::MOST_OUTPUT;
/// The expressions Up and Down go through.
const MOST_HISTORY: usize = 100;
/// A row's height.
const ROW: f64 = 19.0;

const NO_SESSION: &str = "Please start a debug session to evaluate expressions";
const ASK: &str = "Expression to evaluate";
const ASK_GDB: &str = "Expression to evaluate, or -exec and a gdb command";

/// What a line is, which gives its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The program's standard output (and the categories VS Code shows as it).
    Out,
    /// Its standard error.
    Err,
    /// The adapter's own messages (`console`, `important`).
    Console,
    /// An expression evaluated, as it was typed.
    Input,
    /// What it evaluated to.
    Value,
    /// Why it could not be evaluated.
    Failed,
}

/// A line of the console. `open` is an output that did not end its line: what comes next of its kind goes on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
    open: bool,
}

/// A session's lines, each numbered (the numbers go on past the ones dropped).
#[derive(Default)]
pub struct Lines {
    lines: VecDeque<(u64, Line)>,
    next: u64,
}

impl Lines {
    /// An `output` event's text: split at its line ends, its first part put on the line before when that one is of
    /// its kind and was not ended.
    pub fn output(&mut self, kind: Kind, text: &str) {
        let text = strip_ansi(text).replace("\r\n", "\n");
        if text.is_empty() {
            return;
        }
        let ends = text.ends_with('\n');
        let mut parts: Vec<&str> = text.split('\n').collect();
        if ends {
            parts.pop();
        }
        let last = parts.len().saturating_sub(1);
        for (i, part) in parts.into_iter().enumerate() {
            let open = i == last && !ends;
            if i == 0
                && let Some((_, l)) = self.lines.back_mut().filter(|(_, l)| l.open && l.kind == kind)
            {
                l.text.push_str(part);
                l.open = open;
                continue;
            }
            self.push(Line { kind, text: part.to_string(), open });
        }
        self.trim();
    }

    /// Whole lines of the console's own (an expression, its value).
    pub fn say(&mut self, kind: Kind, text: &str) {
        for part in strip_ansi(text).replace("\r\n", "\n").split('\n') {
            self.push(Line { kind, text: part.to_string(), open: false });
        }
        self.trim();
    }

    fn push(&mut self, line: Line) {
        // What comes after a line not ended starts a line of its own.
        if let Some((_, l)) = self.lines.back_mut() {
            l.open = false;
        }
        self.lines.push_back((self.next, line));
        self.next += 1;
    }

    fn trim(&mut self) {
        while self.lines.len() > MOST_LINES {
            self.lines.pop_front();
        }
    }

    pub fn all(&self) -> Vec<(u64, Line)> {
        self.lines.iter().cloned().collect()
    }
}

/// The kind of an `output` event's category, as VS Code colours them.
pub fn kind_of(category: &str) -> Kind {
    match category {
        "stderr" => Kind::Err,
        "console" | "important" => Kind::Console,
        _ => Kind::Out,
    }
}

/// A text without its terminal escape sequences (colours, titles) and the other control characters but the tab
/// and the line ends.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            '\t' | '\n' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// The expressions evaluated before, the newest last, and where Up and Down are in them.
#[derive(Default)]
pub struct History {
    items: Vec<String>,
    at: Option<usize>,
    /// What was in the input before Up, given back by Down past the newest.
    draft: String,
}

impl History {
    /// An expression evaluated: put last (once), and Up starts from it again.
    pub fn add(&mut self, text: &str) {
        self.items.retain(|i| i != text);
        self.items.push(text.to_string());
        if self.items.len() > MOST_HISTORY {
            self.items.remove(0);
        }
        self.at = None;
    }

    /// Up: the one before, `now` kept when it starts; none at the oldest.
    pub fn up(&mut self, now: &str) -> Option<String> {
        let at = match self.at {
            None if self.items.is_empty() => return None,
            None => {
                self.draft = now.to_string();
                self.items.len() - 1
            }
            Some(0) => return None,
            Some(i) => i - 1,
        };
        self.at = Some(at);
        Some(self.items[at].clone())
    }

    /// Down: the one after, else what was typed before Up; none when Up was not pressed.
    pub fn down(&mut self) -> Option<String> {
        let i = self.at?;
        if i + 1 < self.items.len() {
            self.at = Some(i + 1);
            Some(self.items[i + 1].clone())
        } else {
            self.at = None;
            Some(std::mem::take(&mut self.draft))
        }
    }
}

/// What is asked of the adapter for a line typed in the console: the expression and the `evaluate` context. gdb's
/// own adapter runs a `repl` line as a gdb command, so there a plain line is evaluated as an expression (`watch`)
/// and a line after `-exec` is the command.
pub fn evaluated(adapter: &str, text: &str) -> (String, &'static str) {
    if adapter != "gdb" {
        return (text.to_string(), "repl");
    }
    match text.strip_prefix("-exec") {
        Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => (rest.trim().to_string(), "repl"),
        _ => (text.to_string(), "watch"),
    }
}

/// Why an `evaluate` failed, from its response.
fn failure_of(r: &Value) -> String {
    let format = r["body"]["error"]["format"].as_str().filter(|s| !s.is_empty());
    format
        .or(r["message"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("The expression could not be evaluated.")
        .into()
}

#[derive(Default)]
struct Store {
    by: HashMap<String, Lines>,
    history: History,
    told: bool,
    /// Whether a session has started in this window yet (`openOnFirstSessionStart`).
    started: bool,
}

#[derive(Clone, Copy)]
pub struct Console {
    store: RwSignal<Rc<RefCell<Store>>>,
    /// Bumped (once a frame at most) when a session's lines change.
    rev: RwSignal<u64>,
    /// The input's text.
    input: RwSignal<String>,
    /// The frame chosen in the Call Stack, by session; none: the top frame of the thread that stopped.
    frame: RwSignal<Option<(String, i64)>>,
}

impl crate::ext::State for Console {
    fn new(ui: Ui) -> Self {
        Console {
            store: ui.scope.create_rw_signal(Rc::new(RefCell::new(Store::default()))),
            rev: ui.scope.create_rw_signal(0),
            input: ui.scope.create_rw_signal(String::new()),
            frame: ui.scope.create_rw_signal(None),
        }
    }
}

fn store(ui: Ui) -> Rc<RefCell<Store>> {
    ui.state::<Console>().store.get_untracked()
}

/// Sets the frame expressions are evaluated in (the Call Stack's choice); none goes back to the top frame of the
/// thread that stopped. It is let go when the program goes on.
pub fn choose_frame(ui: Ui, session: &str, frame: Option<i64>) {
    let next = frame.map(|f| (session.to_string(), f));
    let c = ui.state::<Console>();
    if c.frame.get_untracked() != next {
        c.frame.set(next);
    }
}

/// Tells the view, once for what came in one go (a chatty program's many lines).
fn changed(ui: Ui) {
    let s = store(ui);
    if std::mem::replace(&mut s.borrow_mut().told, true) {
        return;
    }
    let rev = ui.state::<Console>().rev;
    floem::action::exec_after(Duration::ZERO, move |_| {
        if rev.try_get_untracked().is_some() {
            store(ui).borrow_mut().told = false;
            rev.update(|r| *r += 1);
        }
    });
}

/// A session's lines, made from what it kept of its output the first time (a session taken up from its snapshot).
fn with_lines<R>(ui: Ui, id: &str, f: impl FnOnce(&mut Lines) -> R) -> R {
    let s = store(ui);
    let mut st = s.borrow_mut();
    let lines = st.by.entry(id.to_string()).or_insert_with(|| {
        let mut lines = Lines::default();
        if let Some(s) = session::find(ui, id) {
            s.output.with_untracked(|o| {
                for b in o {
                    lines.output(kind_of(b["category"].as_str().unwrap_or("")), b["output"].as_str().unwrap_or(""));
                }
            });
        }
        lines
    });
    f(lines)
}

/// Says lines in a session's console.
fn say(ui: Ui, id: &str, kind: Kind, text: &str) {
    with_lines(ui, id, |l| l.say(kind, text));
    changed(ui);
}

/// A session's lines as they are now.
#[allow(dead_code)] // For the tests and the parts after this one.
pub fn lines(ui: Ui, id: &str) -> Vec<(u64, Line)> {
    with_lines(ui, id, |l| l.all())
}

/// The session whose lines the console shows: the focused one, else the last (its lines stay after it ended, as
/// VS Code's do, until the next session starts).
fn kept(ui: Ui) -> Option<String> {
    session::focused(ui)
        .map(|s| s.id)
        .or_else(|| session::state(ui).sessions.with_untracked(|all| all.last().map(|s| s.id.clone())))
}

/// Clear Console: the focused session's lines emptied.
pub fn clear(ui: Ui) {
    let Some(id) = kept(ui) else { return };
    with_lines(ui, &id, |l| l.lines.clear());
    ui.state::<Console>().rev.update(|r| *r += 1);
}

/// The line typed evaluated in the focused session: said in its console, then its value or why it failed.
pub fn evaluate(ui: Ui, send: &Send, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let Some(s) = session::focused(ui).filter(|s| !s.ended()) else { return };
    store(ui).borrow_mut().history.add(text);
    say(ui, &s.id, Kind::Input, text);
    let (expression, context) = evaluated(&s.adapter, text);
    let id = s.id.clone();
    let ask = move |ui: Ui, send: &Send, frame: Option<i64>| {
        let mut args = json!({"expression": expression, "context": context});
        if let Some(f) = frame {
            args["frameId"] = json!(f);
        }
        let to = id.clone();
        session::request(ui, send, &id, "evaluate", args, move |ui, _, r| {
            if r["success"] == true {
                let value = r["body"]["result"].as_str().unwrap_or("");
                if !value.is_empty() {
                    say(ui, &to, Kind::Value, value);
                }
            } else {
                say(ui, &to, Kind::Failed, &failure_of(r));
            }
        });
    };
    let chosen = ui.state::<Console>().frame.get_untracked().filter(|(sid, _)| *sid == s.id).map(|(_, f)| f);
    let thread = s.stopped.with_untracked(|b| b.as_ref().and_then(|b| b["threadId"].as_i64()));
    match (chosen, thread) {
        (Some(f), _) => ask(ui, send, Some(f)),
        (None, Some(thread)) => {
            let args = json!({"threadId": thread, "startFrame": 0, "levels": 1});
            session::request(ui, send, &s.id, "stackTrace", args, move |ui, send, r| {
                ask(ui, send, r["body"]["stackFrames"][0]["id"].as_i64());
            });
        }
        (None, None) => ask(ui, send, None),
    }
}

/// The session the console shows (the focused one: the one chosen, else the last that has not ended), followed.
fn shown(ui: Ui) -> Option<(String, String)> {
    let d = session::state(ui);
    let id = d.focused.get();
    d.sessions.with(|all| {
        id.and_then(|id| all.iter().find(|s| s.id == id))
            .or_else(|| all.iter().rev().find(|s| s.state.with(|x| x != ENDED)))
            .map(|s| (s.id.clone(), s.adapter.clone()))
    })
}

/// The view's own content: the focused session's lines, followed to their end, and the input under them.
pub fn view(ui: Ui, send: Send) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Console>());
    let session = ui.scope.create_memo(move |_| shown(ui));
    // The lines stay after the program ended, as VS Code's do, until the next session starts.
    let of = ui.scope.create_memo(move |_| {
        session
            .with(|s| s.as_ref().map(|(id, _)| id.clone()))
            .or_else(|| session::state(ui).sessions.with(|all| all.last().map(|s| s.id.clone())))
    });
    let all = ui.scope.create_memo(move |_| {
        c.rev.track();
        let id = of.get()?;
        Some(lines(ui, &id))
    });
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| ROW)),
        move || all.get().unwrap_or_default().into_iter().collect::<im::Vector<_>>(),
        // The text's length too: an output not ended grows in its row.
        |(n, l): &(u64, Line)| (*n, l.text.len()),
        move |(_, l): (u64, Line)| {
            let kind = l.kind;
            let line = l.text.clone();
            let text = l.text.replace('\t', "    ");
            let input = kind == Kind::Input;
            let chevron = crate::icons::icon("chevron-right", 14.0).style(move |s| {
                s.color(t.get().console_input_icon)
                    .margin_right(2.0)
                    .flex_shrink(0.0_f32)
                    .apply_if(!input, |s| s.hide())
            });
            let words = label(move || text.clone()).style(move |s| {
                let c = t.get();
                let color = match kind {
                    Kind::Err | Kind::Failed => c.console_error,
                    Kind::Console => c.console_warning,
                    Kind::Out | Kind::Input | Kind::Value => c.fg,
                };
                s.color(color).text_clip().font_family(MONO_FONT.clone()).font_size(12.0)
            });
            let row = h_stack((chevron, words)).style(|s| {
                // One line a row (the rows are of one height): a long line is clipped, not wrapped.
                s.height(ROW).items_center().padding_horiz(12.0).flex_shrink(0.0_f32)
            });
            let id = row.id();
            row.on_secondary_click_stop(move |e| {
                popup::open(ui, popup::At::pointer(id, e), menu_of(ui, Some(line.clone()), all))
            })
        },
    )
    .style(|s| s.flex_col().min_width_full());
    let lines_view = scroll(list)
        .scroll_to_percent(move || {
            all.track();
            100.0
        })
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full());
    // Below the last line: the menu with no line to copy.
    let below = lines_view.id();
    let lines_view = lines_view
        .on_secondary_click_stop(move |e| popup::open(ui, popup::At::pointer(below, e), menu_of(ui, None, all)));
    let input = input_of(ui, send, session);
    stack((lines_view, input)).style(move |s| s.size_full().flex_col().background(t.get().panel_bg)).into_any()
}

/// The menu of a line of the console (none: below its lines), as VS Code's: Copy, Copy All, Clear Console.
pub fn menu_of(ui: Ui, line: Option<String>, all: Memo<Option<Vec<(u64, Line)>>>) -> Vec<popup::Item> {
    let text = all.with_untracked(|a| a.iter().flatten().map(|(_, l)| l.text.as_str()).collect::<Vec<_>>().join("\n"));
    let clear = popup::entry("Clear Console", move || clear(ui)).into();
    popup::lines_menu(ui, line, text, vec![clear])
}

/// The input under the lines: Enter evaluates, Up and Down go through the history.
fn input_of(ui: Ui, send: Send, session: floem::reactive::Memo<Option<(String, String)>>) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Console>());
    let focused = ui.scope.create_rw_signal(false);
    let field = text_input(c.input);
    let field = field
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            let next = match &k.key.logical_key {
                Key::Named(NamedKey::Enter) => {
                    let text = c.input.get_untracked();
                    evaluate(ui, &send, &text);
                    Some(String::new())
                }
                Key::Named(NamedKey::ArrowUp) => store(ui).borrow_mut().history.up(&c.input.get_untracked()),
                Key::Named(NamedKey::ArrowDown) => store(ui).borrow_mut().history.down(),
                _ => return EventPropagation::Continue,
            };
            if let Some(next) = next.filter(|n| *n != c.input.get_untracked()) {
                c.input.set(next);
            }
            EventPropagation::Stop
        })
        .on_event_cont(EventListener::FocusGained, move |_| focused.set(true))
        .on_event_cont(EventListener::FocusLost, move |_| focused.set(false))
        .takes_keys(Focus::Input)
        .style(move |s| {
            let col = t.get();
            let s = s
                .width_full()
                .min_width(0.0)
                .height(crate::widgets::look::ROW)
                .border(0.0)
                .background(col.panel_bg)
                .color(col.input_fg)
                .font_family(MONO_FONT.clone())
                .font_size(12.0)
                .cursor_color(Brush::Solid(col.cursor))
                .apply_if(session.with(|s| s.is_none()), |s| s.hide());
            steady_input(s, col.panel_bg, None)
        });
    // The hint is the input's own text when it is empty, as it changes with the session.
    let hint = label(move || match session.get() {
        Some((_, adapter)) if adapter == "gdb" => ASK_GDB,
        Some(_) => ASK,
        None => NO_SESSION,
    })
    .style(move |s| {
        s.absolute()
            .inset_left(30.0)
            .height(crate::widgets::look::ROW)
            .items_center()
            .font_size(12.0)
            .color(t.get().placeholder)
            .apply_if(c.input.with(|i| !i.is_empty()), |s| s.hide())
    });
    let chevron = crate::icons::icon("chevron-right", 14.0)
        .style(move |s| s.color(t.get().console_input_icon).margin_right(4.0).flex_shrink(0.0_f32));
    stack((h_stack((chevron, field)).style(|s| s.items_center().width_full()), hint))
        .style(move |s| {
            let col = t.get();
            s.width_full()
                .flex_shrink(0.0_f32)
                .padding_horiz(12.0)
                .padding_vert(2.0)
                .border_top(1.0)
                .border_color(if focused.get() { col.focus } else { col.panel_border })
                .items_center()
        })
        .into_any()
}

/// The actions in its title: Clear Console.
pub fn actions(ui: Ui, _send: Send) -> Option<AnyView> {
    let t = ui.colors;
    Some(tooltip(action(t, "clear-all", move || clear(ui)), || label(|| "Clear Console")).into_any())
}

/// What a setting said, as text.
fn text_of(v: Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// A session this window started started: the console and Run and Debug shown as the settings say.
fn started(ui: Ui, id: &str) {
    if !session::find(ui, id).is_some_and(|s| s.start.is_object()) {
        return;
    }
    let first = !std::mem::replace(&mut store(ui).borrow_mut().started, true);
    let console = text_of(crate::settings::now(ui, "debug.internalConsoleOptions", None));
    if console == "openOnSessionStart" || (console == "openOnFirstSessionStart" || console.is_empty()) && first {
        ui.reveal(View::DebugConsole);
    }
    if text_of(crate::settings::now(ui, "debug.openDebug", None)) == "openOnSessionStart" {
        ui.reveal(View::Run);
    }
}

/// A session's event: its output put in its console; the frame chosen let go as the program goes on; Run and Debug
/// shown as it stops, when `debug.openDebug` says so.
fn on_event(ui: Ui, id: &str, msg: &Value) {
    let body = &msg["body"];
    match msg["event"].as_str().unwrap_or("") {
        "output" if body["category"] != "telemetry" => {
            let fresh = !store(ui).borrow().by.contains_key(id);
            // A console made now is made from the session's output, which has this event already.
            with_lines(ui, id, |l| {
                if !fresh {
                    l.output(kind_of(body["category"].as_str().unwrap_or("")), body["output"].as_str().unwrap_or(""));
                }
            });
            changed(ui);
        }
        "continued" | "stopped" => {
            let c = ui.state::<Console>();
            if c.frame.with_untracked(|f| f.as_ref().is_some_and(|(s, _)| s == id)) {
                c.frame.set(None);
            }
            let mine = session::find(ui, id).is_some_and(|s| s.start.is_object());
            if msg["event"] == "stopped"
                && mine
                && text_of(crate::settings::now(ui, "debug.openDebug", None)) == "openOnDebugBreak"
            {
                ui.reveal(View::Run);
            }
        }
        _ => {}
    }
}

/// What it adds to the window's registries, once at start: Clear Console, and what it hears of the sessions.
pub fn register(ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    // Made now: its signals, made inside another's run, would be let go with it.
    ui.state::<Console>();
    add(command(CLEAR, "Debug", "Clear Console", |ui, _| clear(ui)));
    session::on_event(|ui, _, id, msg| on_event(ui, id, msg));
}

/// The session's messages that are this part's: a session started (after the session's part has listed it).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] == "debug_started"
        && let Some(id) = m["id"].as_str()
    {
        started(ui, id);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(l: &Lines) -> Vec<(Kind, String)> {
        l.all().into_iter().map(|(_, l)| (l.kind, l.text)).collect()
    }

    #[test]
    fn output_is_split_at_its_line_ends_and_a_line_not_ended_goes_on() {
        let mut l = Lines::default();
        l.output(Kind::Out, "one\ntw");
        l.output(Kind::Out, "o\r\nthree\n");
        l.output(Kind::Err, "oops");
        l.output(Kind::Out, "four\n");
        assert_eq!(
            texts(&l),
            vec![
                (Kind::Out, "one".into()),
                (Kind::Out, "two".into()),
                (Kind::Out, "three".into()),
                (Kind::Err, "oops".into()),
                (Kind::Out, "four".into()),
            ]
        );
    }

    #[test]
    fn the_console_says_its_own_lines_whole_and_keeps_its_last_numbered_on() {
        let mut l = Lines::default();
        l.output(Kind::Out, "half");
        l.say(Kind::Input, "x + 1");
        l.output(Kind::Out, "more");
        assert_eq!(texts(&l)[2], (Kind::Out, "more".into()), "a line said ends the one before");
        for i in 0..MOST_LINES {
            l.say(Kind::Value, &i.to_string());
        }
        assert_eq!(l.lines.len(), MOST_LINES);
        assert_eq!(l.lines.front().map(|(n, _)| *n), Some(3));
    }

    #[test]
    fn escape_sequences_and_control_characters_are_taken_out() {
        assert_eq!(strip_ansi("\u{1b}[1;31mred\u{1b}[0m\tok\u{7}"), "red\tok");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}x\u{1b}]8;;u\u{1b}\\y"), "xy");
    }

    #[test]
    fn categories_take_vs_code_s_colours() {
        assert_eq!(kind_of("stderr"), Kind::Err);
        assert_eq!(kind_of("console"), Kind::Console);
        assert_eq!(kind_of("stdout"), Kind::Out);
        assert_eq!(kind_of(""), Kind::Out);
    }

    #[test]
    fn up_and_down_go_through_the_history_and_back_to_what_was_typed() {
        let mut h = History::default();
        assert_eq!(h.up("x"), None);
        h.add("a");
        h.add("b");
        h.add("a");
        assert_eq!(h.up("draft").as_deref(), Some("a"));
        assert_eq!(h.up("a").as_deref(), Some("b"));
        assert_eq!(h.up("b"), None);
        assert_eq!(h.down().as_deref(), Some("a"));
        assert_eq!(h.down().as_deref(), Some("draft"));
        assert_eq!(h.down(), None);
    }

    #[test]
    fn gdb_evaluates_an_expression_and_runs_a_command_after_exec() {
        assert_eq!(evaluated("debugpy", "x + 1"), ("x + 1".into(), "repl"));
        assert_eq!(evaluated("gdb", "x + 1"), ("x + 1".into(), "watch"));
        assert_eq!(evaluated("gdb", "-exec info registers"), ("info registers".into(), "repl"));
        assert_eq!(evaluated("gdb", "-executable"), ("-executable".into(), "watch"));
    }

    #[test]
    fn a_failure_says_the_adapter_s_words() {
        assert_eq!(failure_of(&json!({"success": false, "message": "not available"})), "not available");
        let r = json!({"success": false, "message": "x", "body": {"error": {"format": "name 'y' is not defined"}}});
        assert_eq!(failure_of(&r), "name 'y' is not defined");
        assert_eq!(failure_of(&json!({"success": false})), "The expression could not be evaluated.");
    }

    #[test]
    fn output_comes_in_and_an_expression_is_evaluated_in_the_top_frame_of_the_thread_that_stopped() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let seen = sent.clone();
        let send: Send = Rc::new(move |v| seen.borrow_mut().push(v));
        register(ui, &send);
        let started = json!({"type": "debug_started", "client": "elsewhere", "id": "s1", "name": "App",
            "adapter": "debugpy", "configuration": {"request": "launch"}});
        session::take(ui, &started, &send);
        take(ui, &started, &send);
        let event = |event: &str, body: Value| {
            json!({"type": "dap_msg", "client": "elsewhere", "id": "s1",
                "msg": {"type": "event", "event": event, "body": body}})
        };
        session::take(ui, &event("output", json!({"category": "stdout", "output": "hel"})), &send);
        session::take(ui, &event("output", json!({"category": "stdout", "output": "lo\n"})), &send);
        session::take(ui, &event("output", json!({"category": "telemetry", "output": "no"})), &send);
        session::take(ui, &event("stopped", json!({"reason": "breakpoint", "threadId": 1})), &send);
        evaluate(ui, &send, " x ");
        let last = || sent.borrow().iter().rev().find(|m| m["type"] == "dap_send").cloned().expect("sent");
        let asked = last();
        assert_eq!(asked["msg"]["command"], "stackTrace");
        let reply = |asked: &Value, body: Value| {
            json!({"type": "dap_msg", "client": asked["client"], "id": "s1", "msg": {"type": "response",
                "request_seq": asked["msg"]["seq"], "success": true, "body": body}})
        };
        session::take(ui, &reply(&asked, json!({"stackFrames": [{"id": 7, "line": 3}]})), &send);
        let asked = last();
        assert_eq!(asked["msg"]["command"], "evaluate");
        assert_eq!(asked["msg"]["arguments"], json!({"expression": "x", "context": "repl", "frameId": 7}));
        session::take(ui, &reply(&asked, json!({"result": "42", "variablesReference": 0})), &send);
        let got: Vec<(Kind, String)> = lines(ui, "s1").into_iter().map(|(_, l)| (l.kind, l.text)).collect();
        assert_eq!(got, vec![(Kind::Out, "hello".into()), (Kind::Input, "x".into()), (Kind::Value, "42".into())]);
        // The program ended: its lines are still the ones shown, and Clear Console empties them.
        session::take(ui, &json!({"type": "debug_state", "id": "s1", "state": session::ENDED}), &send);
        assert_eq!(kept(ui).as_deref(), Some("s1"));
        clear(ui);
        assert!(lines(ui, "s1").is_empty());
    }

    #[test]
    fn a_lines_menu_copies_it_or_all_and_clears_the_console() {
        let ui = Ui::new();
        let mut l = Lines::default();
        l.say(Kind::Input, "x + 1");
        l.say(Kind::Value, "2");
        let lines = l.all();
        let all = floem::reactive::create_memo(move |_| Some(lines.clone()));
        let menu = menu_of(ui, Some("2".into()), all);
        assert_eq!(popup::said(&menu), ["Copy", "Copy All", "-", "Clear Console"]);
        popup::choose(&menu, "Copy All");
        assert_eq!(popup::copied().as_deref(), Some("x + 1\n2"));
        popup::choose(&menu, "Copy");
        assert_eq!(popup::copied().as_deref(), Some("2"));
    }
}
