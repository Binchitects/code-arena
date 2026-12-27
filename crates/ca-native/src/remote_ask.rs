//! The boxes ssh's own questions are answered in, for a window on a host. What every part has (`register`, `take`) is
//! said in `ext.rs`; who asks is the window's process (never a session, whose lines of these kinds are passed over).
//!
//! `remote_ask{host, n, kind, title, text, again, keep}` is answered with `remote_answer{n, answer, keep}` or, by
//! Cancel and Escape, `remote_answer{n, cancel: true}`; `remote_ask_done{n}` takes a box away (ssh ended, or a key
//! was touched). By `kind`:
//! - `key`: a host never seen here: its key's print, **Connect** or Cancel;
//! - `password`, `passphrase`: ssh's own questions, titled from what this computer knows (`title`: the host, or the
//!   key's file), never from the question's words; a tick to use it again while this window is open, when `keep` says
//!   it may be shown;
//! - `host`: a question in the host's own words. Its box looks different and says whose the words are: a host may ask
//!   for anything;
//! - `confirm`: yes or no; `notice`: something to do (touch a security key), with nothing to type.
//!
//! What is typed is drawn as dots, is sent once and wiped, and is in no log and no message but that one. A box is not
//! taken away by a press outside it nor by the window losing the keys. One at a time: another waits.
//!
//! After a link that was up has dropped, no box opens by itself (`remote::may_ask`): such a question is answered
//! cancelled, and the banner says that the host asks again.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use floem::action::remove_overlay;
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, clip, container, empty, h_stack, h_stack_from_iter, label, v_stack};
use floem::{AnyView, IntoView, ViewId};
use serde_json::{Value, json};
use zeroize::Zeroize;

use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::dialog::{self, Tone};
use crate::widgets::{SEMIBOLD, cover, look, quick, solid, window_size};

/// The most characters of a host's words a box shows.
const MOST: usize = 400;
/// The most dots drawn.
const MOST_DOTS: usize = 60;
/// How long a box with nothing to type takes no Enter: one typed at what was there before does not answer it.
const SETTLE: Duration = Duration::from_millis(500);

/// What is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Key,
    Password,
    Passphrase,
    Host,
    Confirm,
    Notice,
}

/// A question, as the window's process asked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub host: String,
    pub n: u64,
    pub kind: Kind,
    /// The box's first line, in the words of the window's process, which knows whose question it is: the host's, or
    /// that of one on the way to it. Empty when it said none.
    pub title: String,
    pub text: String,
    /// The answer before was refused.
    pub again: bool,
    /// The tick may be shown.
    pub keep: bool,
}

impl Ask {
    pub fn of(m: &Value) -> Option<Ask> {
        let word = |k: &str| shown_words(m[k].as_str().unwrap_or(""));
        let kind = match m["kind"].as_str().unwrap_or("") {
            "key" => Kind::Key,
            "password" => Kind::Password,
            "passphrase" => Kind::Passphrase,
            "confirm" => Kind::Confirm,
            "notice" => Kind::Notice,
            // One not known is taken as the host's: the box that warns.
            _ => Kind::Host,
        };
        let host = word("host");
        Some(Ask {
            host,
            n: m["n"].as_u64()?,
            kind,
            title: word("title"),
            text: word("text"),
            again: m["again"] == true,
            // Never for the host's words: they may ask for a code used once.
            keep: m["keep"] == true && matches!(kind, Kind::Password | Kind::Passphrase),
        })
    }

    /// Whether there is something to type.
    pub fn typed(&self) -> bool {
        matches!(self.kind, Kind::Password | Kind::Passphrase | Kind::Host)
    }

    /// The box's first line.
    pub fn heading(&self) -> String {
        let said = match (self.title.as_str(), self.kind) {
            ("", Kind::Key) => format!("Is this really {}?", crate::remote::short(&self.host)),
            ("", Kind::Password) => format!("Password for {}", self.host),
            ("", Kind::Passphrase) => "Passphrase for your key".into(),
            ("", Kind::Host) => format!("{} asks", self.host),
            ("", Kind::Confirm) => "ssh asks".into(),
            ("", Kind::Notice) => "ssh says".into(),
            (title, _) => title.to_string(),
        };
        // What it asks or says follows.
        let more = matches!(self.kind, Kind::Host | Kind::Confirm | Kind::Notice) && !said.ends_with(':');
        if more { said + ":" } else { said }
    }

    /// Whose words a host's question is in: the one host the first line names, else whichever it is.
    fn whose(&self) -> String {
        match self.title.strip_suffix(" asks") {
            Some(who) if !who.contains([',', ' ']) => crate::remote::short(who).to_string(),
            None if self.title.is_empty() => crate::remote::short(&self.host).to_string(),
            _ => "that host".into(),
        }
    }

    /// What is said under it.
    pub fn detail(&self) -> String {
        match self.kind {
            Kind::Key => {
                let key = print_of(&self.text)
                    .map_or_else(|| self.text.clone(), |(kind, print)| format!("Its key is {kind}{print}."));
                format!(
                    "This computer has not connected to it before. {key} Compare it with what the host's administrator \
                     gave you."
                )
            }
            Kind::Password | Kind::Passphrase => "It goes to ssh and is not saved.".into(),
            Kind::Host => format!(
                "These are {}'s words. Type nothing here that belongs to another computer or account.",
                self.whose()
            ),
            Kind::Confirm | Kind::Notice => self.text.clone(),
        }
    }

    /// The buttons: what goes on, then what stops.
    fn buttons(&self) -> Vec<(&'static str, Does)> {
        match self.kind {
            Kind::Key => vec![("Connect", Does::Go), ("Cancel", Does::Cancel)],
            Kind::Confirm => vec![("Yes", Does::Go), ("No", Does::No)],
            Kind::Notice => vec![("Cancel", Does::Cancel)],
            Kind::Password | Kind::Passphrase | Kind::Host => vec![("OK", Does::Go), ("Cancel", Does::Cancel)],
        }
    }
}

/// The key's kind and its print (`ED25519 `, `SHA256:…`) in ssh's question or in words that hold them.
fn print_of(text: &str) -> Option<(String, String)> {
    let mut before = "";
    let mut kind = String::new();
    for word in text.split_whitespace() {
        if let Some(print) = word.strip_prefix("SHA256:") {
            let print: String = print.chars().take_while(|c| c.is_ascii_alphanumeric() || "+/=".contains(*c)).collect();
            return (!print.is_empty()).then(|| (kind, format!("SHA256:{print}")));
        }
        // "ED25519 key fingerprint is SHA256:…", and "ED25519 SHA256:…".
        let named = if word == "key" { before } else { word };
        if named.len() >= 3 && named.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') {
            kind = format!("{named} ");
        }
        before = word;
    }
    None
}

/// Words that may be a host's as a box shows them: on one line, without control signs and signs that turn or hide the
/// writing, [`MOST`] characters at most.
pub fn shown_words(text: &str) -> String {
    plain_words(text, MOST)
}

/// As [`shown_words`], `most` characters at most.
pub fn plain_words(text: &str, most: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            space = count > 0;
            continue;
        }
        if matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{061c}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
        {
            continue;
        }
        if count + usize::from(space) >= most {
            out.push('\u{2026}');
            break;
        }
        if space {
            out.push(' ');
            count += 1;
            space = false;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// What a field with a secret in it shows: a dot for each character, never one of them.
pub fn dots(typed: &str) -> String {
    "\u{2022}".repeat(typed.chars().count().min(MOST_DOTS))
}

/// What a button of a box does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Go,
    No,
    Cancel,
}

/// What is lit in a box: its field, its tick, or a button by its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lit {
    Field,
    Tick,
    Button(usize),
}

/// The stops Tab goes through, in order.
fn stops(a: &Ask) -> Vec<Lit> {
    let mut all = Vec::new();
    if a.typed() {
        all.push(Lit::Field);
    }
    if a.keep {
        all.push(Lit::Tick);
    }
    all.extend((0..a.buttons().len()).map(Lit::Button));
    all
}

/// This part's state in a window.
#[derive(Clone, Copy)]
struct Asks {
    /// The question the box asks now, and those that wait their turn.
    asked: RwSignal<Option<Ask>>,
    waiting: RwSignal<Vec<Ask>>,
    layer: RwSignal<Option<ViewId>>,
    typed: RwSignal<String>,
    tick: RwSignal<bool>,
    lit: RwSignal<Lit>,
    since: RwSignal<Option<Instant>>,
    /// The line about ssh-agent was shown once.
    hinted: RwSignal<bool>,
}

impl crate::ext::State for Asks {
    fn new(ui: Ui) -> Asks {
        let s = ui.scope;
        Asks {
            asked: s.create_rw_signal(None),
            waiting: s.create_rw_signal(Vec::new()),
            layer: s.create_rw_signal(None),
            typed: s.create_rw_signal(String::new()),
            tick: s.create_rw_signal(false),
            lit: s.create_rw_signal(Lit::Field),
            since: s.create_rw_signal(None),
            hinted: s.create_rw_signal(false),
        }
    }
}

fn me(ui: Ui) -> Asks {
    ui.state::<Asks>()
}

/// Whether a box is open.
#[cfg(test)]
pub fn is_open(ui: Ui) -> bool {
    me(ui).asked.with_untracked(Option::is_some)
}

/// The next question that waits, in a box of its own, when none is asked now.
fn next(ui: Ui, send: &Send) {
    let st = me(ui);
    if st.asked.with_untracked(Option::is_some) || st.waiting.with_untracked(Vec::is_empty) {
        return;
    }
    let mut first = None;
    st.waiting.update(|w| first = Some(w.remove(0)));
    let Some(a) = first else { return };
    // Whatever was open under it would have the keys, or cancel this one as it closes.
    crate::widgets::popup::close(ui);
    dialog::cancel(ui);
    quick::cancel(ui);
    wipe(st);
    st.typed.update(|t| t.reserve(256));
    st.tick.set(false);
    st.lit.set(stops(&a).first().copied().unwrap_or(Lit::Button(0)));
    st.since.set(Some(Instant::now()));
    let hint = a.kind == Kind::Host && !st.hinted.get_untracked();
    if hint {
        st.hinted.set(true);
    }
    st.asked.set(Some(a.clone()));
    let size = window_size(ui, None);
    let (keys, draws) = (send.clone(), send.clone());
    let id = cover(
        ui,
        size,
        true,
        move |key, m| pressed(ui, &keys, key, m, || floem::Clipboard::get_contents().ok()),
        || {},
        move |keep| {
            container(solid(body(ui, draws, a, hint, size.width), keep))
                .style(|s| s.absolute().inset(0.0).size_full().items_center().justify_center())
                .into_any()
        },
    );
    st.layer.set(Some(id));
}

/// What was typed overwritten, not only let go of.
fn wipe(st: Asks) {
    if st.typed.with_untracked(|t| !t.is_empty()) {
        st.typed.update(|t| t.zeroize());
    }
}

/// The box asked now closed, and the next one asked.
fn close(ui: Ui, send: &Send) {
    let st = me(ui);
    st.asked.set(None);
    if let Some(id) = st.layer.get_untracked() {
        st.layer.set(None);
        remove_overlay(id);
    }
    wipe(st);
    next(ui, send);
}

/// The box answered as a button says.
fn answer(ui: Ui, send: &Send, does: Does) {
    let st = me(ui);
    let Some(a) = st.asked.get_untracked() else { return };
    match does {
        Does::Cancel => {
            crate::remote_page::cancelled(ui);
            send(json!({"type": "remote_answer", "n": a.n, "cancel": true}));
        }
        Does::No => send(json!({"type": "remote_answer", "n": a.n, "answer": "no", "keep": false})),
        Does::Go if a.typed() => {
            let keep = a.keep && st.tick.get_untracked();
            st.typed.with_untracked(|t| {
                send(json!({"type": "remote_answer", "n": a.n, "answer": t, "keep": keep}));
            });
        }
        Does::Go => send(json!({"type": "remote_answer", "n": a.n, "answer": "yes", "keep": false})),
    }
    close(ui, send);
}

/// A key pressed while a box is asked.
fn pressed(ui: Ui, send: &Send, key: &Key, m: Modifiers, pasted: impl FnOnce() -> Option<String>) {
    let st = me(ui);
    let Some(a) = st.asked.get_untracked() else { return };
    let lit = st.lit.get_untracked();
    let early = !a.typed() && st.since.get_untracked().is_some_and(|t| t.elapsed() < SETTLE);
    let go = |by: isize| {
        let all = stops(&a);
        let at = all.iter().position(|s| *s == lit).unwrap_or(0) as isize;
        st.lit.set(all[(at + by).rem_euclid(all.len() as isize) as usize]);
    };
    let button = |i: usize| a.buttons().get(i).map_or(Does::Cancel, |b| b.1);
    match key {
        Key::Named(NamedKey::Escape) => answer(ui, send, Does::Cancel),
        Key::Named(NamedKey::Tab) => go(if m.shift() { -1 } else { 1 }),
        Key::Named(NamedKey::ArrowRight | NamedKey::ArrowDown) if lit != Lit::Field => go(1),
        Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowUp) if lit != Lit::Field => go(-1),
        // One typed at what was there before this box answers nothing.
        Key::Named(NamedKey::Enter | NamedKey::Space) if early => {}
        Key::Named(NamedKey::Enter) => answer(
            ui,
            send,
            match lit {
                Lit::Button(i) => button(i),
                Lit::Field | Lit::Tick => Does::Go,
            },
        ),
        Key::Named(NamedKey::Space) if lit == Lit::Tick => st.tick.update(|on| *on = !*on),
        Key::Named(NamedKey::Space) if lit != Lit::Field => {
            if let Lit::Button(i) = lit {
                answer(ui, send, button(i));
            }
        }
        _ if a.typed() => {
            type_in(st, key, m, pasted);
            if lit != Lit::Field {
                st.lit.set(Lit::Field);
            }
        }
        _ => {}
    }
}

/// A key of the field: typed at its end, in place, so that no copy of what is typed is left behind.
fn type_in(st: Asks, key: &Key, m: Modifiers, pasted: impl FnOnce() -> Option<String>) {
    let held = m.contains(Modifiers::CONTROL) || m.contains(Modifiers::META);
    match key {
        Key::Character(c) if held && c.eq_ignore_ascii_case("u") => wipe(st),
        Key::Named(NamedKey::Backspace) if held => wipe(st),
        Key::Named(NamedKey::Backspace) => {
            if st.typed.with_untracked(|t| !t.is_empty()) {
                st.typed.update(|t| {
                    t.pop();
                });
            }
        }
        _ => {
            if let Some(mut more) = quick::typed_key("", key, m, pasted) {
                if !more.is_empty() {
                    st.typed.update(|t| t.push_str(&more));
                }
                more.zeroize();
            }
        }
    }
}

/// A box: what is asked, the field, the tick, the buttons.
fn body(ui: Ui, send: Send, a: Ask, hint: bool, window: f64) -> impl IntoView {
    let (t, st) = (ui.colors, me(ui));
    let theirs = a.kind == Kind::Host;
    let heading = a.heading();
    let head = label(move || heading.clone()).style(|s| {
        s.min_width(0.0)
            .font_size(look::TEXT_LG)
            .font_weight(*SEMIBOLD)
            .line_height(1.4)
            .text_overflow(TextOverflow::Wrap)
    });
    let mark = icon("remote", 18.0).style(move |s| {
        s.flex_shrink(0.0_f32)
            .margin_right(look::GAP)
            .margin_top(2.0)
            .color(t.get().notify_warning)
            .apply_if(!theirs, |s| s.hide())
    });
    let head = h_stack((mark, head)).style(|s| s.items_start().min_width(0.0));
    // The host's words, apart from ours: set in, with a line at their left, in quotation marks.
    let quoted = a.text.clone();
    let words = container(
        label(move || if quoted.is_empty() { "(no words)".into() } else { format!("\u{201c}{quoted}\u{201d}") })
            .style(|s| s.min_width(0.0).line_height(1.5).text_overflow(TextOverflow::Wrap)),
    )
    .style(move |s| {
        let c = t.get();
        s.margin_top(look::GAP_LG)
            .padding_horiz(look::GAP_LG)
            .padding_vert(look::GAP)
            .min_width(0.0)
            .border_left(3.0)
            .border_color(c.notify_warning)
            .background(c.editor_bg)
            .apply_if(!theirs, |s| s.hide())
    });
    let under = a.detail();
    // Smaller about a key: its print is compared sign by sign, so it is to stand on one line.
    let print = a.kind == Kind::Key;
    let detail = label(move || under.clone()).style(move |s| {
        s.margin_top(look::GAP)
            .line_height(1.5)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .apply_if(print, |s| s.font_size(look::TEXT_SM))
    });
    let again = a.again;
    let refused = label(|| "It was not accepted. Try again.")
        .style(move |s| s.margin_top(look::GAP).line_height(1.5).color(t.get().error).apply_if(!again, |s| s.hide()));
    let field: AnyView = if a.typed() {
        let row = h_stack((
            clip(label(move || st.typed.with(|x| dots(x)))).style(|s| s.min_width(0.0)),
            empty().style(move |s| {
                s.width(1.0)
                    .height(16.0)
                    .flex_shrink(0.0_f32)
                    .background(t.get().cursor)
                    .apply_if(st.lit.get() != Lit::Field, |s| s.hide())
            }),
        ))
        .style(|s| s.items_center().height_full().min_width(0.0));
        container(row)
            .on_click_stop(move |_| st.lit.set(Lit::Field))
            .style(move |s| {
                let c = t.get();
                s.width_full()
                    .min_width(0.0)
                    .height(look::H_LG)
                    .margin_top(look::GAP_LG)
                    .padding_horiz(6.0)
                    .border(1.0)
                    .border_radius(look::R_MD)
                    .border_color(if st.lit.get() == Lit::Field { c.focus } else { c.input_border })
                    .background(c.input_bg)
                    .color(c.input_fg)
                    .cursor(CursorStyle::Text)
            })
            .into_any()
    } else {
        empty().into_any()
    };
    let hinted = label(|| "With a key in ssh-agent nothing is asked.").style(move |s| {
        s.margin_top(look::GAP)
            .font_size(look::TEXT_SM)
            .line_height(1.5)
            .color(t.get().desc)
            .apply_if(!hint, |s| s.hide())
    });
    let keep = a.keep;
    let tick = h_stack((
        container(icon("check", 14.0).style(move |s| s.apply_if(!st.tick.get(), |s| s.hide()))).style(move |s| {
            let c = t.get();
            let lit = st.lit.get() == Lit::Tick;
            s.width(18.0)
                .height(18.0)
                .flex_shrink(0.0_f32)
                .items_center()
                .justify_center()
                .border(1.0)
                .border_radius(look::R_SM)
                .border_color(if lit { c.focus } else { c.checkbox_border })
                .outline(if lit { look::RING_STRONG } else { 0.0 })
                .outline_color(c.focus)
                .background(c.checkbox_bg)
                .color(c.checkbox_fg)
        }),
        label(|| "Use it again if the connection drops, until this window closes")
            .style(|s| s.margin_left(look::GAP).min_width(0.0).line_height(1.4).text_overflow(TextOverflow::Wrap)),
    ))
    .on_click_stop(move |_| st.tick.update(|on| *on = !*on))
    .style(move |s| {
        s.margin_top(look::GAP_LG)
            .items_center()
            .min_width(0.0)
            .cursor(CursorStyle::Pointer)
            .apply_if(!keep, |s| s.hide())
    });
    let row = h_stack_from_iter(a.buttons().into_iter().enumerate().map(move |(i, (words, does))| {
        let send = send.clone();
        let tone = if does == Does::Go { Tone::Default } else { Tone::Other };
        // A press answers once: a second of a double click falls on nothing.
        let once = Rc::new(Cell::new(false));
        label(move || words)
            .on_click_stop(move |_| {
                if !once.replace(true) {
                    answer(ui, &send, does);
                }
            })
            .style(move |s| dialog::button_look(s, &t.get(), tone, st.lit.get() == Lit::Button(i)))
    }))
    .style(dialog::button_row);
    v_stack((head, words, refused, detail, field, hinted, tick, row)).style(move |s| {
        let c = t.get();
        // The host's box looks different from ssh's own.
        dialog::panel(s, &c, window).apply_if(theirs, |s| s.border_color(c.notify_warning))
    })
}

/// What it adds to the window's registries, once at start (nothing: its boxes are laid over the window as they come).
pub fn register(_ui: Ui, _send: &Send) {}

/// The window process's questions, taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = me(ui);
    match m["type"].as_str().unwrap_or("") {
        "remote_ask" => {
            let Some(a) = Ask::of(m) else { return false };
            if !crate::remote::may_ask(ui, &a.host) {
                crate::remote::asks_again(ui, a.kind);
                send(json!({"type": "remote_answer", "n": a.n, "cancel": true}));
                return false;
            }
            let known = st.asked.with_untracked(|q| q.as_ref().is_some_and(|q| q.n == a.n))
                || st.waiting.with_untracked(|w| w.iter().any(|q| q.n == a.n));
            if !known {
                st.waiting.update(|w| w.push(a));
                next(ui, send);
            }
        }
        "remote_ask_done" => {
            let Some(n) = m["n"].as_u64() else { return false };
            st.waiting.update(|w| w.retain(|q| q.n != n));
            if st.asked.with_untracked(|q| q.as_ref().is_some_and(|q| q.n == n)) {
                close(ui, send);
            }
        }
        // The ssh that asked has signed in or ended: a box it left would be answered to nobody.
        "remote_link" if matches!(m["state"].as_str(), Some("up" | "lost" | "failed")) => {
            let theirs = |q: &Ask| m["host"] == q.host.as_str();
            st.waiting.update(|w| w.retain(|q| !theirs(q)));
            if st.asked.with_untracked(|q| q.as_ref().is_some_and(theirs)) {
                close(ui, send);
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn heard() -> (Send, Rc<RefCell<Vec<Value>>>) {
        let said = Rc::new(RefCell::new(Vec::<Value>::new()));
        let s = said.clone();
        (Rc::new(move |v| s.borrow_mut().push(v)), said)
    }

    /// A window on a host, still being connected.
    fn on_host(send: &Send) -> Ui {
        let ui = Ui::new();
        crate::remote::take(ui, &link("connecting"), send);
        ui
    }

    fn link(state: &str) -> Value {
        json!({"type": "remote_link", "host": "sara@devbox", "state": state})
    }

    fn ask(n: u64, kind: &str, more: Value) -> Value {
        let mut m = json!({"type": "remote_ask", "host": "sara@devbox", "n": n, "kind": kind, "text": "",
                           "again": false, "keep": false});
        for (k, v) in more.as_object().cloned().unwrap_or_default() {
            m[k] = v;
        }
        m
    }

    fn typing(ui: Ui, send: &Send, text: &str) {
        for c in text.chars() {
            let key = if c == ' ' { Key::Named(NamedKey::Space) } else { Key::Character(c.to_string().into()) };
            pressed(ui, send, &key, Modifiers::empty(), || None);
        }
    }

    fn named(ui: Ui, send: &Send, key: NamedKey) {
        pressed(ui, send, &Key::Named(key), Modifiers::empty(), || None);
    }

    #[test]
    fn a_password_is_drawn_as_dots_sent_once_and_wiped() {
        let (send, said) = heard();
        let ui = on_host(&send);
        take(ui, &ask(7, "password", json!({"keep": true, "text": "sara@devbox's password: "})), &send);
        assert!(is_open(ui));
        typing(ui, &send, "not a real 1");
        let st = me(ui);
        let shown = st.typed.with_untracked(|t| dots(t));
        assert_eq!(shown, "\u{2022}".repeat(12), "a dot for each, and nothing of what was typed");
        named(ui, &send, NamedKey::Backspace);
        assert_eq!(st.typed.with_untracked(|t| t.chars().count()), 11);
        assert!(said.borrow().is_empty(), "nothing is said while it is typed");
        named(ui, &send, NamedKey::Enter);
        assert_eq!(
            said.borrow().as_slice(),
            [json!({"type": "remote_answer", "n": 7, "answer": "not a real ", "keep": false})],
            "whole, its last space too"
        );
        assert!(!is_open(ui));
        assert!(st.typed.with_untracked(String::is_empty), "wiped");
        assert!(dots(&"x".repeat(5000)).chars().count() <= MOST_DOTS);
    }

    #[test]
    fn the_words_of_a_box_are_ssh_s_own_or_said_to_be_the_host_s() {
        let of = |m: Value| Ask::of(&m).expect("a question");
        let p = of(ask(1, "password", json!({"keep": true})));
        assert_eq!(p.heading(), "Password for sara@devbox");
        assert_eq!(p.detail(), "It goes to ssh and is not saved.");
        assert!(p.keep);
        let k = of(ask(1, "passphrase", json!({"title": "Passphrase for the key /home/me/.ssh/id_ed25519"})));
        assert_eq!(k.heading(), "Passphrase for the key /home/me/.ssh/id_ed25519");
        // The first line is the window's process's where it says one: the host may be one on the way.
        let key = of(ask(1, "key", json!({"title": "Is this really jump?", "text": "ED25519 SHA256:abc"})));
        assert_eq!(key.heading(), "Is this really jump?");
        let j = of(ask(1, "host", json!({"title": "me@jump asks", "text": "Code: "})));
        assert_eq!(j.heading(), "me@jump asks:");
        assert!(j.detail().starts_with("These are jump's words."), "{}", j.detail());
        let either = of(ask(1, "host", json!({"title": "devbox, or a host on the way to it, asks", "text": "Code: "})));
        assert!(either.detail().starts_with("These are that host's words."), "{}", either.detail());
        // A host that dresses its question as ssh's: its words are shown as its own, and it has no tick.
        let h = of(ask(1, "host", json!({"text": "Enter passphrase for key '/home/me/.ssh/id': ", "keep": true})));
        assert_eq!(h.heading(), "sara@devbox asks:");
        assert_eq!(h.text, "Enter passphrase for key '/home/me/.ssh/id':");
        assert!(h.detail().starts_with("These are devbox's words. Type nothing here that belongs to another"));
        assert!(!h.keep, "a code may be used once");
        assert_eq!(of(ask(1, "one_added_later", json!({}))).kind, Kind::Host, "one not known is the host's");
    }

    #[test]
    fn a_host_never_seen_shows_its_key_s_print() {
        let ssh = "The authenticity of host 'devbox (192.0.2.7)' can't be established.\nED25519 key fingerprint is \
                   SHA256:ohD8VZEXGWo6Ez8GSEJQ9WpafgLFsOfLOtGGQCQo6Og.\nThis key is not known by any other names.\nAre \
                   you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let a = Ask::of(&ask(1, "key", json!({"text": ssh}))).expect("a question");
        assert_eq!(a.heading(), "Is this really devbox?");
        assert_eq!(
            a.detail(),
            "This computer has not connected to it before. Its key is ED25519 \
             SHA256:ohD8VZEXGWo6Ez8GSEJQ9WpafgLFsOfLOtGGQCQo6Og. Compare it with what the host's administrator gave you."
        );
        assert_eq!(
            print_of("ED25519 SHA256:abc+/9"),
            Some(("ED25519 ".to_string(), "SHA256:abc+/9".to_string())),
            "the two alone"
        );
        assert_eq!(print_of("no print here"), None);
    }

    #[test]
    fn a_host_s_words_are_shown_without_signs_that_hide_or_turn_them_and_not_whole() {
        assert_eq!(shown_words("\u{1b}[2JVerif\u{202e}ication\r\n code:\u{200b} "), "[2JVerification code:");
        assert_eq!(shown_words("a\n\n\nb\tc"), "a b c", "no line of its own for words that could pass for ours");
        let long = shown_words(&"\u{e9}".repeat(10_000));
        assert_eq!(long.chars().count(), MOST + 1);
        assert!(long.ends_with('\u{2026}'));
    }

    #[test]
    fn cancel_and_escape_stop_and_the_tick_goes_along() {
        let (send, said) = heard();
        let ui = on_host(&send);
        take(ui, &ask(1, "password", json!({"keep": true})), &send);
        named(ui, &send, NamedKey::Escape);
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_answer", "n": 1, "cancel": true})));
        take(ui, &ask(2, "password", json!({"keep": true, "again": true})), &send);
        typing(ui, &send, "made up");
        named(ui, &send, NamedKey::Tab);
        named(ui, &send, NamedKey::Space);
        named(ui, &send, NamedKey::Enter);
        assert_eq!(
            said.borrow().last(),
            Some(&json!({"type": "remote_answer", "n": 2, "answer": "made up", "keep": true}))
        );
        // The tick is off again in the next box.
        take(ui, &ask(3, "password", json!({"keep": true})), &send);
        assert!(!me(ui).tick.get_untracked());
    }

    #[test]
    fn an_enter_typed_before_a_key_is_shown_does_not_accept_it() {
        let (send, said) = heard();
        let ui = on_host(&send);
        take(ui, &ask(1, "key", json!({"text": "ED25519 SHA256:abc"})), &send);
        named(ui, &send, NamedKey::Enter);
        named(ui, &send, NamedKey::Space);
        assert!(said.borrow().is_empty() && is_open(ui));
        me(ui).since.set(Instant::now().checked_sub(SETTLE));
        named(ui, &send, NamedKey::Enter);
        assert_eq!(
            said.borrow().last(),
            Some(&json!({"type": "remote_answer", "n": 1, "answer": "yes", "keep": false}))
        );
    }

    #[test]
    fn questions_come_one_at_a_time_and_go_when_ssh_ends() {
        let (send, said) = heard();
        let ui = on_host(&send);
        take(ui, &ask(1, "notice", json!({"text": "Confirm user presence for key ED25519-SK"})), &send);
        take(ui, &ask(2, "password", json!({"title": "Password for jump"})), &send);
        take(ui, &ask(2, "password", json!({"title": "Password for jump"})), &send);
        let now = || me(ui).asked.get_untracked().map(|a| a.n);
        assert_eq!(now(), Some(1));
        // Touched: the notice goes by itself.
        take(ui, &json!({"type": "remote_ask_done", "n": 1}), &send);
        assert_eq!(now(), Some(2));
        typing(ui, &send, "half");
        take(ui, &link("failed"), &send);
        assert!(!is_open(ui));
        assert!(me(ui).typed.with_untracked(String::is_empty));
        assert!(said.borrow().is_empty(), "nothing was answered");
    }

    #[test]
    fn no_box_opens_by_itself_after_a_drop_until_the_person_asks_to_connect() {
        let (send, said) = heard();
        let ui = on_host(&send);
        let link = |state: &str| crate::remote::take(ui, &link(state), &send);
        link("up");
        link("lost");
        link("connecting");
        take(ui, &ask(9, "password", json!({})), &send);
        assert!(!is_open(ui), "nobody asked for it");
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_answer", "n": 9, "cancel": true})));
        link("failed");
        assert_eq!(
            crate::remote::banner_now(ui).as_deref(),
            Some("The link to sara@devbox dropped. devbox asks for your password again.")
        );
        // Reconnect pressed: the box may open.
        crate::remote::reconnect(ui, &send);
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_reconnect"})));
        link("connecting");
        take(ui, &ask(10, "password", json!({})), &send);
        assert!(is_open(ui));
    }
}
