//! The Output view, as VS Code's: a channel for each language server this window started (picked in its title),
//! with what the window saw of it (its start, its log messages, why it ended) and under them the last lines it
//! wrote to its standard error, as the driver keeps them (`lsp_log`, asked again every two seconds while the view
//! is shown). Clear Output empties the channel shown; Restart starts its server again. What every part has
//! (`register`, `take`) is said in `ext.rs`; what a view has (`READY`, `view`, `actions`), in `layout.rs`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use floem::prelude::*;
use floem::reactive::Memo;
use floem::views::{VirtualDirection, VirtualItemSize};
use floem::{AnyView, IntoView, View as _};
use serde_json::{Value, json};

use crate::layout::View;
use crate::lsp::client;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{MONO_FONT, action, quick};

/// Whether the view is in the window.
pub const READY: bool = true;

/// VS Code's commands of the view.
pub const CLEAR: &str = "workbench.output.action.clearOutput";
pub const CHANNELS: &str = "workbench.action.showOutputChannels";

/// The lines a channel keeps.
const MOST_LINES: usize = 1000;
/// How often the standard error of the channel shown is asked for while the view is shown.
const POLL: Duration = Duration::from_secs(2);
/// A row's height.
const ROW: f64 = 18.0;

/// What is said when no channel has anything yet.
const EMPTY: &str = "A language server's messages show here once one starts: open a file of a language it serves, \
                     in a trusted folder.";

/// A channel: its server's id and name, and its lines, each numbered (the numbers go on past the ones dropped).
struct Channel {
    id: String,
    name: String,
    lines: VecDeque<(u64, String)>,
}

/// A server's standard error, as the driver last said it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stderr {
    pub lines: Vec<String>,
    pub exit: Option<i64>,
    pub refused: String,
    pub running: bool,
}

#[derive(Default)]
struct Store {
    channels: Vec<Channel>,
    next: u64,
    told: bool,
    polling: bool,
}

/// A row of the view: a line of the channel, the standard error's heading, or one of its lines.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Line(u64, String),
    Heading(String),
    Err(usize, String),
}

#[derive(Clone, Copy)]
pub struct Output {
    store: RwSignal<Rc<RefCell<Store>>>,
    /// Bumped (once a frame at most) when a channel's lines change.
    rev: RwSignal<u64>,
    /// The channel picked; none: the first.
    picked: RwSignal<Option<String>>,
    stderr: RwSignal<HashMap<String, Rc<Stderr>>>,
    /// The channels' ids and names, for the title's picker.
    names: Memo<Vec<(String, String)>>,
}

impl crate::ext::State for Output {
    fn new(ui: Ui) -> Self {
        let store = ui.scope.create_rw_signal(Rc::new(RefCell::new(Store::default())));
        let rev = ui.scope.create_rw_signal(0u64);
        let names = ui.scope.create_memo(move |_| {
            rev.track();
            store.with_untracked(|s| s.borrow().channels.iter().map(|c| (c.id.clone(), c.name.clone())).collect())
        });
        Output {
            store,
            rev,
            picked: ui.scope.create_rw_signal(None),
            stderr: ui.scope.create_rw_signal(HashMap::new()),
            names,
        }
    }
}

fn store(ui: Ui) -> Rc<RefCell<Store>> {
    ui.state::<Output>().store.get_untracked()
}

/// A line of text as the channel shows it: the time it came, then its lines.
pub fn stamped(at: &str, text: &str) -> Vec<String> {
    text.trim_end_matches(['\n', '\r'])
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            let l = l.trim_end_matches('\r');
            if i == 0 { format!("[{at}] {l}") } else { l.to_string() }
        })
        .collect()
}

/// Puts lines at the end of a channel, the oldest dropped past what it keeps.
fn push(lines: &mut VecDeque<(u64, String)>, next: &mut u64, new: Vec<String>) {
    for l in new {
        lines.push_back((*next, l));
        *next += 1;
    }
    while lines.len() > MOST_LINES {
        lines.pop_front();
    }
}

/// Says something in a server's channel (made the first time).
pub fn log(ui: Ui, id: &str, name: &str, text: &str) {
    let at = chrono::Local::now().format("%H:%M:%S").to_string();
    let s = store(ui);
    let queued = {
        let mut st = s.borrow_mut();
        let st = &mut *st;
        let at_ = match st.channels.iter().position(|c| c.id == id) {
            Some(i) => i,
            None => {
                st.channels.push(Channel { id: id.into(), name: name.into(), lines: VecDeque::new() });
                st.channels.len() - 1
            }
        };
        push(&mut st.channels[at_].lines, &mut st.next, stamped(&at, text));
        std::mem::replace(&mut st.told, true)
    };
    if !queued {
        let rev = ui.state::<Output>().rev;
        // Told once for what came in one go (a server's many log lines).
        floem::action::exec_after(Duration::ZERO, move |_| {
            if let Some(s) = rev.try_get_untracked().map(|_| store(ui)) {
                s.borrow_mut().told = false;
                rev.update(|r| *r += 1);
            }
        });
    }
}

/// Whether a channel's last line is the last line of this text (a first line after its time).
pub fn last_says(ui: Ui, id: &str, text: &str) -> bool {
    let Some(want) = stamped("", text).pop() else { return false };
    let s = store(ui);
    let s = s.borrow();
    let last = s.channels.iter().find(|c| c.id == id).and_then(|c| c.lines.back());
    let single = !text.trim_end_matches(['\n', '\r']).contains('\n');
    last.is_some_and(|(_, l)| {
        if single {
            l.split_once("] ").is_some_and(|(_, said)| said == want.trim_start_matches("[] "))
        } else {
            *l == want
        }
    })
}

/// A channel's lines, as they are now.
#[allow(dead_code)]
pub fn lines(ui: Ui, id: &str) -> Vec<String> {
    let s = store(ui);
    let s = s.borrow();
    s.channels.iter().find(|c| c.id == id).map(|c| c.lines.iter().map(|(_, l)| l.clone()).collect()).unwrap_or_default()
}

/// The channel shown: the one picked, else the first.
pub fn shown(ui: Ui) -> Option<String> {
    let o = ui.state::<Output>();
    let picked = o.picked.get_untracked();
    let s = store(ui);
    let s = s.borrow();
    picked.filter(|p| s.channels.iter().any(|c| c.id == *p)).or_else(|| s.channels.first().map(|c| c.id.clone()))
}

/// The view on a server's channel (or the one it shows), its standard error asked for.
pub fn show(ui: Ui, send: &Send, id: Option<&str>) {
    if let Some(id) = id {
        let exists = store(ui).borrow().channels.iter().any(|c| c.id == id);
        if !exists {
            let name = client::server(ui, id).map(|s| s.name).unwrap_or_else(|| id.to_string());
            store(ui).borrow_mut().channels.push(Channel { id: id.into(), name, lines: VecDeque::new() });
            let rev = ui.state::<Output>().rev;
            rev.update(|r| *r += 1);
        }
        let picked = ui.state::<Output>().picked;
        if picked.get_untracked().as_deref() != Some(id) {
            picked.set(Some(id.to_string()));
        }
    }
    ui.reveal(View::Output);
    if let Some(id) = shown(ui) {
        send(json!({"type": "lsp_log", "server": id}));
    }
}

/// Clear Output: the channel shown emptied.
pub fn clear(ui: Ui) {
    let Some(id) = shown(ui) else { return };
    if let Some(c) = store(ui).borrow_mut().channels.iter_mut().find(|c| c.id == id) {
        c.lines.clear();
    }
    let o = ui.state::<Output>();
    o.rev.update(|r| *r += 1);
    if o.stderr.with_untracked(|e| e.contains_key(&id)) {
        o.stderr.update(|e| {
            e.remove(&id);
        });
    }
}

/// Picks the channel shown.
fn pick_channel(ui: Ui, send: &Send) {
    let names = ui.state::<Output>().names.get_untracked();
    if names.is_empty() {
        return;
    }
    let items = names.iter().map(|(id, name)| quick::item(id, name)).collect();
    let current = shown(ui).unwrap_or_default();
    let send = send.clone();
    quick::pick("").placeholder("Select the output channel to show").items(items).active(&current).open(
        ui,
        move |it| {
            if let Some(it) = it {
                show(ui, &send, Some(&it.id));
            }
        },
    );
}

/// The rows of a channel: its lines, then its server's standard error (why its start was refused, how it ended).
pub fn rows(lines: &[(u64, String)], err: Option<&Stderr>) -> Vec<Row> {
    let mut rows: Vec<Row> = lines.iter().map(|(n, l)| Row::Line(*n, l.clone())).collect();
    let Some(e) = err.filter(|e| !e.lines.is_empty() || !e.refused.is_empty()) else { return rows };
    let ended = match (e.running, e.exit) {
        (false, Some(code)) => format!(" (ended, exit code {code})"),
        _ => String::new(),
    };
    rows.push(Row::Heading(format!("STANDARD ERROR{ended}")));
    if !e.refused.is_empty() {
        rows.push(Row::Err(0, e.refused.clone()));
    }
    rows.extend(e.lines.iter().enumerate().map(|(i, l)| Row::Err(i + 1, l.clone())));
    rows
}

/// The view's own content: the channel shown, followed to its end.
pub fn view(ui: Ui, _send: Send) -> AnyView {
    let (t, o) = (ui.colors, ui.state::<Output>());
    let all = ui.scope.create_memo(move |_| {
        o.rev.track();
        let id = o.picked.get();
        let s = o.store.get_untracked();
        let s = s.borrow();
        let ch = id.as_ref().and_then(|p| s.channels.iter().find(|c| c.id == *p)).or(s.channels.first());
        let ch = ch?;
        let lines: Vec<(u64, String)> = ch.lines.iter().cloned().collect();
        let err = o.stderr.with(|e| e.get(&ch.id).cloned());
        Some(rows(&lines, err.as_deref()))
    });
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| ROW)),
        move || all.get().unwrap_or_default().into_iter().collect::<im::Vector<_>>(),
        |r: &Row| match r {
            Row::Line(n, _) => (0u8, *n as usize, String::new()),
            Row::Heading(h) => (1, 0, h.clone()),
            Row::Err(i, l) => (2, *i, l.clone()),
        },
        move |r: Row| {
            let (text, dim, head) = match r {
                Row::Line(_, l) => (l, false, false),
                Row::Heading(h) => (h, true, true),
                Row::Err(_, l) => (l, true, false),
            };
            let line = text.clone();
            let row = label(move || text.replace('\t', "    ")).style(move |s| {
                let c = t.get();
                // One line a row (the rows are of one height): a long line scrolls sideways, not wrapped.
                s.height(ROW)
                    .text_clip()
                    .items_center()
                    .padding_horiz(12.0)
                    .flex_shrink(0.0_f32)
                    .color(if dim { c.desc } else { c.fg })
                    .apply_if(!head, |s| s.font_family(MONO_FONT.clone()).font_size(12.0))
                    .apply_if(head, |s| s.font_size(11.0).font_weight(floem::text::Weight::BOLD).margin_top(4.0))
            });
            let id = row.id();
            row.on_secondary_click_stop(move |e| {
                crate::widgets::popup::open(
                    ui,
                    crate::widgets::popup::At::pointer(id, e),
                    menu_of(ui, Some(line.clone()), all),
                )
            })
        },
    )
    .style(|s| s.flex_col().min_width_full());
    let filled = scroll(list)
        .scroll_to_percent(move || {
            all.track();
            100.0
        })
        .style(move |s| s.size_full().apply_if(all.with(|a| a.is_none()), |s| s.hide()));
    let below = filled.id();
    let filled = filled.on_secondary_click_stop(move |e| {
        crate::widgets::popup::open(ui, crate::widgets::popup::At::pointer(below, e), menu_of(ui, None, all))
    });
    let empty = label(|| EMPTY)
        .style(move |s| s.padding(12.0).color(t.get().desc).apply_if(all.with(|a| a.is_some()), |s| s.hide()));
    stack((filled, empty)).style(move |s| s.size_full().flex_col().background(t.get().panel_bg)).into_any()
}

/// The text of a row as Copy gives it.
fn row_text(r: &Row) -> &str {
    match r {
        Row::Line(_, l) | Row::Heading(l) | Row::Err(_, l) => l,
    }
}

/// The menu of a line of the channel shown (none: below its lines), as VS Code's: Copy, Copy All, Clear Output.
pub fn menu_of(ui: Ui, line: Option<String>, all: Memo<Option<Vec<Row>>>) -> Vec<crate::widgets::popup::Item> {
    let text = all.with_untracked(|a| a.iter().flatten().map(row_text).collect::<Vec<_>>().join("\n"));
    let clear = crate::widgets::popup::entry("Clear Output", move || clear(ui)).into();
    crate::widgets::popup::lines_menu(ui, line, text, vec![clear])
}

/// The actions in its title: the channel shown (pick another), Restart its server, Clear Output.
pub fn actions(ui: Ui, send: Send) -> Option<AnyView> {
    let (t, o) = (ui.colors, ui.state::<Output>());
    let name = ui.scope.create_memo(move |_| {
        let picked = o.picked.get();
        o.names.with(|n| picked.and_then(|p| n.iter().find(|(id, _)| *id == p)).or(n.first()).map(|(_, n)| n.clone()))
    });
    let pick_send = send.clone();
    let channel = h_stack((
        label(move || name.get().unwrap_or_else(|| "No output yet".into())).style(|s| s.font_size(12.0)),
        crate::icons::icon("chevron-down", 14.0),
    ))
    .on_click_stop(move |_| pick_channel(ui, &pick_send))
    .style(move |s| {
        let c = t.get();
        s.items_center()
            .gap(4.0)
            .height(crate::widgets::look::H_MD)
            .padding_horiz(6.0)
            .margin_right(4.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_MD)
            .border_color(c.settings_dropdown_border)
            .background(c.settings_dropdown_bg)
            .color(c.menu_fg)
            .cursor(floem::style::CursorStyle::Pointer)
    });
    let restart_send = send.clone();
    let restart = tooltip(
        action(t, "debug-restart", move || {
            if let Some(id) = shown(ui) {
                client::restart(ui, &restart_send, &id);
            }
        }),
        || label(|| "Restart Language Server"),
    )
    .style(move |s| s.apply_if(name.with(|n| n.is_none()), |s| s.hide()));
    let clear_all = tooltip(action(t, "clear-all", move || clear(ui)), || label(|| "Clear Output"));
    Some(h_stack((channel, restart, clear_all)).style(|s| s.items_center().gap(2.0)).into_any())
}

/// Asks for the standard error of the channel shown every two seconds while the view is shown.
fn poll(ui: Ui, send: Send) {
    floem::action::exec_after(POLL, move |_| {
        let s = store(ui);
        if !ui.view_shown(View::Output) {
            s.borrow_mut().polling = false;
            return;
        }
        if let Some(id) = shown(ui) {
            send(json!({"type": "lsp_log", "server": id}));
        }
        poll(ui, send);
    });
}

/// What it adds to the window's registries, once at start: Clear Output, Show Output Channels, and the polling
/// of the standard error while the view is shown.
pub fn register(ui: Ui, send: &Send) {
    use crate::commands::{add, command};
    // Made now: its memo, made inside another's run, would leave what that run reads after it unfollowed.
    ui.state::<Output>();
    add(command(CLEAR, "Output", "Clear Output", |ui, _| clear(ui)));
    add(command(CHANNELS, "Output", "Show Output Channels...", pick_channel));
    let send = send.clone();
    ui.scope.create_effect(move |_| {
        if !ui.view_shown(View::Output) {
            return;
        }
        let s = store(ui);
        if std::mem::replace(&mut s.borrow_mut().polling, true) {
            return;
        }
        poll(ui, send.clone());
    });
}

/// The session's messages that are this part's: a server's standard error (`lsp_log`), kept for its channel.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] != "lsp_log" {
        return false;
    }
    let Some(id) = m["server"].as_str() else { return false };
    let err = Stderr {
        lines: m["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).map(String::from).collect(),
        exit: m["exit"].as_i64(),
        refused: m["refused"].as_str().or(m["error"].as_str()).unwrap_or("").to_string(),
        running: m["running"].as_bool().unwrap_or(false),
    };
    let o = ui.state::<Output>();
    if o.stderr.with_untracked(|e| e.get(id).map(|x| **x == err).unwrap_or(err == Stderr::default())) {
        return false;
    }
    o.stderr.update(|e| {
        e.insert(id.to_string(), Rc::new(err));
    });
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_stamped_and_split() {
        assert_eq!(stamped("10:00:00", "one\r\ntwo\n"), vec!["[10:00:00] one".to_string(), "two".to_string()]);
    }

    #[test]
    fn a_channel_keeps_its_last_lines_numbered_on() {
        let (mut lines, mut next) = (VecDeque::new(), 0);
        push(&mut lines, &mut next, (0..MOST_LINES + 5).map(|i| i.to_string()).collect());
        assert_eq!(lines.len(), MOST_LINES);
        assert_eq!(lines.front(), Some(&(5, "5".to_string())));
        assert_eq!(next, MOST_LINES as u64 + 5);
    }

    #[test]
    fn the_standard_error_follows_the_lines_with_how_it_ended() {
        let err = Stderr { lines: vec!["panic".into()], exit: Some(101), refused: String::new(), running: false };
        let r = rows(&[(3, "[1] a".into())], Some(&err));
        assert_eq!(
            r,
            vec![
                Row::Line(3, "[1] a".into()),
                Row::Heading("STANDARD ERROR (ended, exit code 101)".into()),
                Row::Err(1, "panic".into())
            ]
        );
        assert_eq!(rows(&[], Some(&Stderr::default())), vec![]);
    }

    #[test]
    fn a_log_goes_to_its_servers_channel_and_clear_empties_the_one_shown() {
        let ui = Ui::new();
        log(ui, "rust-analyzer", "rust-analyzer", "Starting.");
        log(ui, "gopls", "gopls", "Starting.\nsecond");
        assert_eq!(lines(ui, "gopls").len(), 2);
        assert_eq!(shown(ui).as_deref(), Some("rust-analyzer"));
        clear(ui);
        assert!(lines(ui, "rust-analyzer").is_empty());
        assert_eq!(lines(ui, "gopls").len(), 2);
    }

    #[test]
    fn a_lines_menu_copies_it_or_all_and_clears_the_channel() {
        let ui = Ui::new();
        let all = floem::reactive::create_memo(|_| {
            Some(vec![
                Row::Line(0, "started".into()),
                Row::Heading("STANDARD ERROR".into()),
                Row::Err(1, "boom".into()),
            ])
        });
        let menu = menu_of(ui, Some("boom".into()), all);
        assert_eq!(crate::widgets::popup::said(&menu), ["Copy", "Copy All", "-", "Clear Output"]);
        crate::widgets::popup::choose(&menu, "Copy");
        assert_eq!(crate::widgets::popup::copied().as_deref(), Some("boom"));
        crate::widgets::popup::choose(&menu, "Copy All");
        assert_eq!(crate::widgets::popup::copied().as_deref(), Some("started\nSTANDARD ERROR\nboom"));
        // Below the lines: nothing to copy but all of them.
        let below = crate::widgets::popup::said(&menu_of(ui, None, all));
        assert_eq!(below, ["Copy (dimmed)", "Copy All", "-", "Clear Output"]);
    }
}
