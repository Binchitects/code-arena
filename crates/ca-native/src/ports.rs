//! The Ports view, beside the Terminal in the panel. In a Code Studio workspace on Arena's servers the Ports panel
//! lists what the workspace's programs listen on and forwards them (Arena's own page has it); here, and in Code Studio
//! through the relay (`code-arena ide --connect`), the folder is on this machine, so its ports are its own, at
//! localhost, and the view says so.
//!
//! In a window on an SSH host it lists the ports the session's programs listen on there (`ports{items: [{port,
//! program, offer}]}`, the host's word) and those forwarded to this computer (`remote_forwards{items: [{port,
//! local}]}`, this computer's): each port, its program, its address here, and Open in Browser, Copy Address, Stop or
//! Forward; Forward a Port… takes one that is not listed. A port newly listened on is offered once in the corner
//! (`offer`), with Not for This Folder (`ports_never`). Nothing is forwarded or opened but by a click. What every part
//! has (`register`, `take`) is said in `ext.rs`; what a view has (`READY`, `view`, `actions`), in `layout.rs`.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::TextOverflow;
use floem::views::{Decorators, container, dyn_stack, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::state::{Send, Ui};
use crate::widgets::{self, look, quick, toast};

/// Whether the view is in the window.
pub const READY: bool = true;

/// Forward a Port…, VS Code's id.
pub const FORWARD: &str = "remote-explorer.forwardPort";

/// What the view says: the old Code Arena's words for a folder on this machine.
pub const HERE: &str = "Here the folder is on this machine: what its programs listen on is at localhost already.";

/// The most ports listed, and the most offered in the corner at one time: how many a host says is its own to choose.
const MOST: usize = 200;
const MOST_OFFERED: usize = 3;

/// What the view says in a window on an SSH host while nothing listens there.
pub fn on_host(host: &str) -> String {
    let short = crate::remote::short(host);
    format!(
        "The folder is on {host}. A program started there that listens on a port is listed here, and is reached from \
         this computer once you forward its port. A link to {short}'s localhost, in the chat or the terminal, does \
         that by itself when you click it."
    )
}

/// A port of the host's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Row {
    pub port: u16,
    /// The program that listens, in the host's words; empty: not known.
    pub program: String,
    /// Where it is on this computer; empty: not forwarded.
    pub local: String,
}

/// The rows: every port listened on and every one forwarded, by their numbers.
pub fn rows(listening: &[(u16, String)], forwards: &[(u16, String)]) -> Vec<Row> {
    let mut all: Vec<Row> = listening
        .iter()
        .map(|(port, program)| Row { port: *port, program: program.clone(), local: String::new() })
        .collect();
    for (port, local) in forwards {
        match all.iter_mut().find(|r| r.port == *port) {
            Some(r) => r.local = local.clone(),
            None => all.push(Row { port: *port, program: String::new(), local: local.clone() }),
        }
    }
    all.sort_by_key(|r| r.port);
    all.dedup_by_key(|r| r.port);
    all
}

fn port_of(v: &Value) -> Option<u16> {
    v.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0)
}

/// The ports the host says its programs listen on: each with its program, and whether to offer it.
fn listening(m: &Value) -> Vec<(u16, String, bool)> {
    let items = m["items"].as_array().into_iter().flatten().take(MOST);
    items
        .filter_map(|i| {
            let program = crate::remote_ask::shown_words(i["program"].as_str().unwrap_or(""));
            Some((port_of(&i["port"])?, program, i["offer"] == true))
        })
        .collect()
}

/// The ports forwarded: each with its address on this computer.
fn forwarded(m: &Value) -> Vec<(u16, String)> {
    let items = m["items"].as_array().into_iter().flatten();
    items
        .filter_map(|i| {
            let at = match (port_of(&i["local"]), i["local"].as_str()) {
                (Some(p), _) => format!("localhost:{p}"),
                (None, Some(at)) if !at.is_empty() => at.to_string(),
                _ => return None,
            };
            Some((port_of(&i["port"])?, at))
        })
        .collect()
}

/// This part's state in a window.
#[derive(Clone, Copy)]
struct Ports {
    listening: RwSignal<Vec<(u16, String)>>,
    forwards: RwSignal<Vec<(u16, String)>>,
    /// The ports offered in the corner, each once, with its toast (0: answered).
    offered: RwSignal<Vec<(u16, u64)>>,
}

impl crate::ext::State for Ports {
    fn new(ui: Ui) -> Ports {
        let s = ui.scope;
        Ports {
            listening: s.create_rw_signal(Vec::new()),
            forwards: s.create_rw_signal(Vec::new()),
            offered: s.create_rw_signal(Vec::new()),
        }
    }
}

/// The port forwarded and opened in the browser here.
fn open(send: &Send, port: u16) {
    send(json!({"type": "remote_forward", "url": format!("http://localhost:{port}/")}));
}

fn forward(send: &Send, port: u16) {
    send(json!({"type": "remote_forward", "port": port}));
}

/// "Not for This Folder": the host's driver offers it no more.
pub fn never(send: &Send, port: u16) {
    send(json!({"type": "ports_never", "port": port}));
}

/// A port newly listened on offered in the corner.
fn offer(ui: Ui, port: u16) {
    let st = ui.state::<Ports>();
    let host = crate::remote::host_now().map(|h| crate::remote::short(&h)).unwrap_or_default();
    let answered = move |ui: Ui| {
        ui.state::<Ports>().offered.update(|o| o.iter_mut().filter(|x| x.0 == port).for_each(|x| x.1 = 0));
    };
    let id = toast::info_of(&format!("{host} listens on port {port}."))
        .source("Ports")
        .action("Open in Browser", move |ui, send| {
            answered(ui);
            open(send, port);
        })
        .action("Forward", move |ui, send| {
            answered(ui);
            forward(send, port);
        })
        .action("Not for This Folder", move |ui, send| {
            answered(ui);
            never(send, port);
        })
        .show_in(ui);
    st.offered.update(|o| o.push((port, id)));
}

/// Forward a Port…: its number asked.
fn forward_one(ui: Ui, send: &Send) {
    let send = send.clone();
    let host = crate::remote::host_now().map(|h| crate::remote::short(&h)).unwrap_or_default();
    quick::input("Forward a Port")
        .placeholder("5173")
        .prompt(&format!("The port a program listens on at {host}"))
        .validate(|v| typed_port(v).is_none().then(|| "A number from 1 to 65535 is needed.".into()))
        .open(ui, move |v| {
            if let Some(port) = v.as_deref().and_then(typed_port) {
                forward(&send, port);
            }
        });
}

fn typed_port(v: &str) -> Option<u16> {
    v.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

/// The width of a row's port and of its program and address.
const PORT: f64 = 70.0;
const WORDS: f64 = 200.0;

/// The view's own content: on this machine the one sentence, on a host its ports.
pub fn view(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let st = ui.state::<Ports>();
    let all = create_memo(move |_| st.listening.with(|l| st.forwards.with(|f| rows(l, f))));
    let empty = move || crate::remote::host(ui).is_none() || all.with(Vec::is_empty);
    let words = move || crate::remote::host(ui).map_or_else(|| HERE.to_string(), |h| on_host(&h));
    let sentence = container(label(words).style(move |s| {
        s.font_size(13.0).line_height(1.4).color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0)
    }))
    .style(move |s| {
        s.width_full().min_width(0.0).padding_horiz(20.0).padding_vert(10.0).apply_if(!empty(), |s| s.hide())
    });
    let head = h_stack((
        label(|| "Port").style(|s| s.width(PORT).flex_shrink(0.0_f32)),
        label(|| "Program").style(|s| s.width(WORDS)),
        label(|| "Address Here").style(|s| s.width(WORDS)),
    ))
    .style(move |s| {
        s.width_full().height(look::ROW).padding_horiz(20.0).items_center().font_size(look::TEXT_XS).color(t.get().desc)
    });
    let list =
        dyn_stack(move || all.get(), Row::clone, move |r| row(ui, &send, r)).style(|s| s.flex_col().width_full());
    let table = scroll(v_stack((head, list)).style(|s| s.width_full().min_width(0.0)))
        .style(move |s| s.size_full().min_height(0.0).apply_if(empty(), |s| s.hide()));
    v_stack((sentence, table)).style(|s| s.size_full().min_height(0.0)).into_any()
}

/// A port's row: its number, its program, its address here, and what can be done with it.
fn row(ui: Ui, send: &Send, r: Row) -> AnyView {
    let t = ui.colors;
    let port = r.port;
    let here = !r.local.is_empty();
    let act = |glyph: &'static str, tip: &'static str, on: fn(Ui, &Send, &Row), shown: bool| {
        let (send, r) = (send.clone(), r.clone());
        widgets::tip::tooltip(widgets::action(t, glyph, move || on(ui, &send, &r)), move || label(move || tip))
            .style(move |s| s.flex_shrink(0.0_f32).apply_if(!shown, |s| s.hide()))
    };
    let acts = h_stack((
        act("globe", "Open in Browser", |_, send, r| open(send, r.port), true),
        act("copy", "Copy Address", |ui, _, r| widgets::popup::copy(ui, r.local.clone()), here),
        act("arrow-swap", "Forward", |_, send, r| forward(send, r.port), !here),
        act("close", "Stop", |_, send, r| send(json!({"type": "remote_forward_stop", "port": r.port})), here),
    ))
    .style(|s| s.gap(look::GAP_SM).items_center());
    let (program, local) = (r.program.clone(), r.local.clone());
    h_stack((
        label(move || port.to_string()).style(|s| s.width(PORT).flex_shrink(0.0_f32)),
        label(move || program.clone()).style(|s| s.width(WORDS).min_width(0.0).text_ellipsis()),
        label(move || if local.is_empty() { "not forwarded".into() } else { local.clone() })
            .style(move |s| s.width(WORDS).min_width(0.0).text_ellipsis().apply_if(!here, |s| s.color(t.get().desc))),
        acts,
    ))
    .style(move |s| {
        s.width_full()
            .height(look::ROW_MENU)
            .padding_horiz(20.0)
            .items_center()
            .font_size(look::TEXT)
            .hover(|s| s.background(t.get().list_hover))
    })
    .into_any()
}

/// The actions in its title: Forward a Port… in a window on a host.
pub fn actions(ui: Ui, send: Send) -> Option<AnyView> {
    let t = ui.colors;
    let add = widgets::action(t, "add", move || {
        commands::run(ui, &send, FORWARD);
    });
    let tip = widgets::tip::tooltip(add, || label(|| "Forward a Port..."));
    Some(tip.style(move |s| s.apply_if(crate::remote::host(ui).is_none(), |s| s.hide())).into_any())
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    commands::add(command(FORWARD, "Remote-SSH", "Forward a Port...", forward_one).when(crate::remote::is_on_host));
}

/// The messages that are this part's, taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let st = ui.state::<Ports>();
    let kind = m["type"].as_str().unwrap_or("");
    if !matches!(kind, "ports" | "remote_forwards") || !crate::remote::is_on_host(ui) {
        return false;
    }
    if kind == "remote_forwards" {
        let now = forwarded(m);
        if st.forwards.with_untracked(|was| *was != now) {
            st.forwards.set(now);
        }
        return false;
    }
    let now = listening(m);
    // One that listens no more is offered again when it comes back.
    let gone: Vec<(u16, u64)> =
        st.offered.with_untracked(|o| o.iter().filter(|x| !now.iter().any(|n| n.0 == x.0)).copied().collect());
    if !gone.is_empty() {
        gone.iter().filter(|x| x.1 > 0).for_each(|x| toast::dismiss(ui, x.1));
        st.offered.update(|o| o.retain(|x| !gone.contains(x)));
    }
    let open_already = |p: u16| st.forwards.with_untracked(|f| f.iter().any(|x| x.0 == p));
    let known = st.offered.get_untracked();
    let new = now.iter().filter(|n| n.2 && !open_already(n.0) && !known.iter().any(|k| k.0 == n.0));
    for (i, (port, ..)) in new.enumerate() {
        // More at one time are in the view, with no word in the corner.
        if i < MOST_OFFERED { offer(ui, *port) } else { st.offered.update(|o| o.push((*port, 0))) }
    }
    let now: Vec<(u16, String)> = now.into_iter().map(|(p, program, _)| (p, program)).collect();
    if st.listening.with_untracked(|was| *was != now) {
        st.listening.set(now);
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::layout::View;

    #[test]
    fn the_view_is_in_the_panel_with_its_words() {
        assert!(View::Ports.written());
        assert!(HERE.starts_with("Here the folder is on this machine"));
        let words = on_host("dev@box");
        assert!(words.starts_with("The folder is on dev@box."), "{words}");
        assert!(words.contains("once you forward its port"), "nothing is forwarded by itself: {words}");
    }

    #[test]
    fn a_port_is_listed_with_its_program_and_its_address_here_and_offered_once() {
        let said = Rc::new(RefCell::new(Vec::<Value>::new()));
        let s = said.clone();
        let send: Send = Rc::new(move |v| s.borrow_mut().push(v));
        let ui = Ui::new();
        let ports = |items: Value| json!({"type": "ports", "items": items});
        let one = json!([{"port": 5173, "program": "node", "offer": true}, {"port": 0}, {"port": 70000}]);
        take(ui, &ports(one.clone()), &send);
        assert_eq!(toast::count(ui), 0, "a local window lists nothing");
        crate::remote::take(ui, &json!({"type": "remote_link", "host": "sara@devbox", "state": "up"}), &send);
        take(ui, &ports(one.clone()), &send);
        take(ui, &ports(one), &send);
        assert_eq!(toast::count(ui), 1, "said twice, offered once");
        assert!(said.borrow().is_empty(), "nothing is forwarded or opened by itself");
        let now = || {
            let st = ui.state::<Ports>();
            rows(&st.listening.get_untracked(), &st.forwards.get_untracked())
        };
        assert_eq!(now(), [Row { port: 5173, program: "node".into(), local: String::new() }]);
        let items = json!([{"port": 5173, "local": 40123}, {"port": 8080, "local": "localhost:8080"}]);
        take(ui, &json!({"type": "remote_forwards", "items": items}), &send);
        assert_eq!(now()[0].local, "localhost:40123");
        assert_eq!(now()[1], Row { port: 8080, program: String::new(), local: "localhost:8080".into() });
        // Gone and come again: offered again; one forwarded already is not.
        take(ui, &ports(json!([])), &send);
        assert_eq!(toast::count(ui), 0);
        take(ui, &ports(json!([{"port": 5173, "offer": true}, {"port": 3000, "offer": false}])), &send);
        assert_eq!(toast::count(ui), 0);
        // A host that says very many fills neither the corner nor the list.
        let many: Vec<Value> = (1..5000).map(|p| json!({"port": p, "offer": true})).collect();
        take(ui, &ports(json!(many)), &send);
        assert_eq!((toast::count(ui), now().len()), (MOST_OFFERED, MOST + 2));
    }

    #[test]
    fn a_port_typed_is_a_number_a_port_may_have() {
        assert_eq!(typed_port(" 5173 "), Some(5173));
        for bad in ["", "0", "65536", "-1", "http", "80/tcp"] {
            assert_eq!(typed_port(bad), None, "{bad}");
        }
    }
}
