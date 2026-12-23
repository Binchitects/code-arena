//! A step of an answer in the thread: its words, then its calls (`tools.rs`: their line, or their cards). Over them
//! its thinking, one quiet row: "Thinking… 12 s" while the model thinks (with a "Skip thinking" pill), "Thought for
//! 12 s" once the answer begins, "Thought process" in a thread read again; a click opens it to its words, while it
//! thinks too (its newest words in view then).
//! Under a finished answer's last step its footer, drawn while the pointer is over the step or the keys are on it:
//! copy the answer, the thumbs, and an info icon whose tooltip says the model, how long the turn took (the model's
//! part, the calls' and the time it waited for the person), the tokens it read and wrote and its cost when known. A
//! turn stopped or failed shows its time as well; one that ended in a step of calls only has the footer under that
//! step.
//!
//! A turn's steps come as the session says them: words (and thinking) until `step_end`, then that step's calls; words
//! after them begin the next step (`Ui::step`), and a `step_end` with no words before it is a step of calls only. A
//! thread read back has a step for each answer the session kept, so it shows the same steps.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use floem::IntoView;
use floem::action::exec_after;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo, create_rw_signal};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use serde_json::{Value, json};

use super::control;
use super::slots::{self, ItemSlot};
use crate::icons::icon;
use crate::model::{Answer, Item, Kind, Thought, Usage};
use crate::state::{Send, Ui};
use crate::widgets::look;
use crate::widgets::tip::tooltip;

pub(super) fn view(ui: Ui, answer: Answer, send: Send) -> impl IntoView {
    let text = answer.text;
    // Told only when it changes, not at each word streamed.
    let silent = create_memo(move |_| text.with(String::is_empty));
    // Its calls hidden when they draw nothing (all in the line of the step before, or hidden), so no gap is left.
    let calls = create_memo(move |_| super::tools::draws(ui, answer));
    // Words selected in it may be quoted in a reply (`quotes.rs`).
    super::quotes::around(ui, send.clone(), answer, move |quoting| {
        v_stack((
            container(crate::prose::answer_quoting(ui, text, Some(quoting), Some(super::thread::cap(ui))))
                .style(move |s| s.width_full().min_width(0.0).apply_if(silent.get(), |s| s.hide())),
            super::tools::list(ui, send, answer).style(move |s| s.apply_if(!calls.get(), |s| s.hide())),
        ))
        .style(|s| s.gap(8.0).width_full())
        .into_any()
    })
}

/// What it adds to the window's registries, once at start: the thinking over an answer, the footer under it.
pub fn register(_ui: Ui, _send: &Send) {
    // Built once the step thinks, and on its turn's last step once the turn has ended.
    slots::add_item(ItemSlot::AnswerTop, "thinking", 10, |ui, send, item| match &item.kind {
        Kind::Assistant(answer) => {
            let answer = *answer;
            slots::when(
                move || answer.reasoning.with(|r| !r.is_empty()),
                move || thinking(ui, send.clone(), answer).into_any(),
            )
        }
        _ => empty().into_any(),
    });
    slots::add_item(ItemSlot::AnswerFoot, "footer", 20, |ui, send, item| match &item.kind {
        Kind::Assistant(answer) => {
            let (id, answer) = (item.id, *answer);
            slots::when(
                move || answer.usage.with(Option::is_some) || super::rating::wanted(ui, id, answer),
                move || footer(ui, send.clone(), id, answer).into_any(),
            )
        }
        _ => empty().into_any(),
    });
}

/// The session's messages that are an answer's (its words and thinking as they come, how long it thought, its
/// turn's end), taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "text" => {
            if let Kind::Assistant(answer) = ui.step().kind {
                answer.text.update(|t| t.push_str(m["delta"].as_str().unwrap_or("")));
            }
        }
        "step_end" => ui.end_step(),
        "reasoning" => {
            if let Kind::Assistant(answer) = ui.step().kind {
                let delta = m["delta"].as_str().unwrap_or("");
                // Thinking again after a call: its words go on after those before, and the block ticks again.
                let again = answer.thought.with_untracked(Option::is_some);
                answer.reasoning.update(|r| {
                    if again && !r.is_empty() {
                        r.push_str("\n\n");
                    }
                    r.push_str(delta)
                });
                if again {
                    answer.thought.set(None);
                }
            }
        }
        "thought" => {
            let ms = m["ms"].as_u64().unwrap_or(0);
            // An answer cut by a message sent meanwhile (it goes on under its bubble) ends its thinking too.
            for answer in still_thinking(ui) {
                answer.thought.set(Some(Thought { ms, cut_short: m["cut_short"] == true }));
            }
            if let Some(answer) = last_answer(ui)
                && answer.thought.with_untracked(Option::is_none)
            {
                answer.thought.set(Some(Thought { ms, cut_short: m["cut_short"] == true }));
            }
        }
        "turn_end" => {
            ui.running.set(false);
            // Words after the turn (a command's) are not its last step's.
            if let Some(Item { kind: Kind::Assistant(answer), .. }) = ui.last_step() {
                answer.ended.set(true);
            }
            send(json!({"type": "changes"}));
            // A thinking the session did not say the end of (a face from before) ends with the turn.
            for answer in still_thinking(ui) {
                answer.thought.set(Some(Thought { ms: 0, cut_short: m["ok"] != true }));
            }
            // Its time however it ended: on its answer, else (the model said nothing) on the line saying it ended.
            let answer = turn_answer(ui);
            if let Some(answer) = answer {
                finished(answer, &m["usage"], m["model"].as_str());
            }
            ui.items.with_untracked(|l| {
                for i in l {
                    if let Kind::Ask { answer, .. } = &i.kind
                        && answer.get_untracked().is_none()
                    {
                        answer.set(Some("gone".into()));
                    }
                }
            });
            let ended = match (m["ok"] == true, m["stopped"] == true) {
                (true, _) => "ok",
                (false, true) => "stopped",
                (false, false) => "failed",
            };
            let alone = m["usage"]["ms"].as_u64().or(m["ms"].as_u64()).filter(|_| answer.is_none());
            if let Some(line) = end_line(ended, m["error"].as_str(), alone) {
                ui.push(line);
            }
        }
        _ => {}
    }
    false
}

/// The line a turn that did not end well leaves under it, by how it ended as the session says it (`ended`:
/// "stopped", "failed" with its `error`, "interrupted"): none for one that ended well, or still runs. With the time
/// it took (`after`) when it has no answer whose footer says it.
pub(super) fn end_line(ended: &str, error: Option<&str>, after: Option<u64>) -> Option<Kind> {
    let error = error.unwrap_or("The turn failed.");
    match (ended, after) {
        ("stopped", Some(ms)) => Some(Kind::Notice(format!("Stopped after {}.", duration(ms)))),
        ("stopped", None) => Some(Kind::Notice("Stopped.".into())),
        ("failed", Some(ms)) => Some(Kind::Error(format!("{error} (after {})", duration(ms)))),
        ("failed", None) => Some(Kind::Error(error.to_string())),
        ("interrupted", _) => Some(Kind::Error("Interrupted: Code Arena closed before the turn ended.".into())),
        _ => None,
    }
}

/// The answer of the last question: the last answer in the thread, none when a request comes after it.
fn last_answer(ui: Ui) -> Option<Answer> {
    ui.items.with_untracked(|l| {
        l.iter().rev().take_while(|i| !matches!(i.kind, Kind::User(_))).find_map(|i| match i.kind {
            Kind::Assistant(a) => Some(a),
            _ => None,
        })
    })
}

/// The last turn's last answer, where the driver keeps its time: a message the turn read after it (taken in) is
/// within the turn; none when a request comes after it.
fn turn_answer(ui: Ui) -> Option<Answer> {
    ui.items.with_untracked(|l| {
        l.iter().rev().take_while(|i| !matches!(&i.kind, Kind::User(q) if !q.taken_in)).find_map(|i| match i.kind {
            Kind::Assistant(a) => Some(a),
            _ => None,
        })
    })
}

/// The steps of the last question that have thought and were not told the end of it: the last step, and one before
/// a message read while it worked (the next step went on under that message's bubble).
fn still_thinking(ui: Ui) -> Vec<Answer> {
    ui.items.with_untracked(|l| {
        l.iter()
            .rev()
            .take_while(|i| !matches!(i.kind, Kind::User(_)))
            .filter_map(|i| match i.kind {
                Kind::Assistant(a)
                    if a.thought.with_untracked(Option::is_none) && a.reasoning.with_untracked(|r| !r.is_empty()) =>
                {
                    Some(a)
                }
                _ => None,
            })
            .collect()
    })
}

/// What its turn used, set on a finished answer: `{prompt, cached, completion, ms, tools_ms, wait_ms, model, cost?}`
/// as the session says it at the turn's end (however it ended) and keeps it with the thread. The model, when not in
/// it, as said beside it.
fn finished(answer: Answer, usage: &Value, model: Option<&str>) {
    let Some(u) = Usage::from_json(usage) else { return };
    let model = usage["model"].as_str().or(model).unwrap_or("");
    if !model.is_empty() {
        answer.model.set(model.to_string());
    }
    answer.usage.set(Some(u));
}

/// A step the session kept (an answer of the model's, with its calls), as an item of its own: its words all said.
pub(super) fn kept(ui: Ui, msg: &Value, running: bool) -> Item {
    let item = Item { id: ui.id(), kind: Kind::assistant(ui.scope) };
    if let Kind::Assistant(answer) = item.kind {
        answer.text.set(msg["text"].as_str().unwrap_or("").to_string());
        answer.tools.set(super::tools::kept(msg, running));
        answer.ended.set(true);
        // Its thinking, ended: "Thought process" (how long it took is not kept).
        if let Some(reasoning) = msg["reasoning"].as_str().filter(|r| !r.is_empty()) {
            answer.reasoning.set(reasoning.to_string());
            answer.thought.set(Some(Thought::default()));
        }
        // What its turn used, kept on the turn's last step.
        finished(answer, &msg["usage"], None);
        // The person's rating of it (`rating.rs`), kept on its last message with what they said.
        if let Some(r) = crate::model::Rated::from_json(&msg["rating"]) {
            answer.rating.set(Some(r.up));
            answer.rated.set(Some(r));
        }
    }
    item
}

/// How long, as the chat says it: "12 s", "2 min 5 s".
pub fn duration(ms: u64) -> String {
    let s = ms.div_ceil(1000).max(u64::from(ms > 0));
    if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) }
}

/// The block's title while the model thinks: "Thinking… 12 s".
pub fn thinking_title(secs: u64) -> String {
    format!("Thinking\u{2026} {secs} s")
}

/// The block's title when the thinking ended: "Thought for 12 s", ", cut short" when it was; "Thought process"
/// when how long is not known (a thread read again).
pub fn thought_title(t: Thought) -> String {
    if t.ms == 0 {
        return "Thought process".into();
    }
    let mut s = format!("Thought for {}", duration(t.ms));
    if t.cut_short {
        s.push_str(", cut short");
    }
    s
}

/// Tokens in short: 950, 8.6K, 12K, 1.2M.
pub fn tokens(n: u64) -> String {
    let short = |v: f64, unit: &str| {
        let s = if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") };
        format!("{}{unit}", s.trim_end_matches(".0"))
    };
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => short(n as f64 / 1000.0, "K"),
        _ => short(n as f64 / 1_000_000.0, "M"),
    }
}

/// A count with its thousands marked: 8,600.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The tokens in the footer: "8.6K in (73% cached) · 1.2K out".
pub fn usage_line(u: &Usage) -> String {
    let cached = (u.cached * 100).checked_div(u.prompt).filter(|_| u.cached > 0);
    let cached = cached.map(|p| format!(" ({p}% cached)")).unwrap_or_default();
    format!("{} in{cached} \u{b7} {} out", tokens(u.prompt), tokens(u.completion))
}

/// The same, exact, for its tooltip: "8,600 tokens in, 6,278 of them cached; 1,200 tokens out".
pub fn usage_tip(u: &Usage) -> String {
    let cached = if u.cached > 0 { format!(", {} of them cached", thousands(u.cached)) } else { String::new() };
    format!("{} tokens in{cached}; {} tokens out", thousands(u.prompt), thousands(u.completion))
}

/// Where the turn's time went, for the footer's tooltip: "Took 1 min 5 s: 1 min of work (the model 40 s, the calls
/// 20 s) and 5 s waiting for you". Waiting for the person is not the work's. The whole alone when its parts were not
/// measured (a turn of the terminal's). None when no time is said.
pub fn time_tip(u: &Usage) -> Option<String> {
    if u.ms == 0 {
        return None;
    }
    if u.tools_ms.is_none() && u.wait_ms.is_none() {
        return Some(format!("Took {}", duration(u.ms)));
    }
    // Said in whole seconds that add up: the model's and the calls' make the work, the work's and the wait's the
    // whole (the calls' as they are, the model's what is left of the work, the wait's what is left of the whole).
    let secs = |ms: u64| ms.div_ceil(1000);
    let wait = u.wait_ms.unwrap_or(0).min(u.ms);
    let calls = u.tools_ms.unwrap_or(0).min(u.ms - wait);
    let mut split = format!("the model {}", duration(secs(u.ms - wait).saturating_sub(secs(calls)) * 1000));
    if calls > 0 {
        split.push_str(&format!(", the calls {}", duration(calls)));
    }
    let waited = secs(u.ms) - secs(u.ms - wait);
    Some(if waited > 0 {
        let work = duration(u.ms - wait);
        format!("Took {}: {work} of work ({split}) and {} waiting for you", duration(u.ms), duration(waited * 1000))
    } else {
        format!("Took {}: {split}", duration(u.ms))
    })
}

/// A short time as the speed words say it: "0.8 s", "3.2 s" under ten seconds, then as the chat says it.
pub fn short_time(ms: u64) -> String {
    if ms >= 10_000 { duration(ms) } else { format!("{:.1} s", ms as f64 / 1000.0) }
}

/// Tokens a second: "41 tok/s", "3.5 tok/s" under ten.
pub fn speed_words(tok_s: f64) -> String {
    let tenth = (tok_s * 10.0).round() / 10.0;
    if tenth < 10.0 {
        format!("{tenth:.1} tok/s").replace(".0 tok/s", " tok/s")
    } else {
        format!("{} tok/s", tok_s.round())
    }
}

/// The speed's part of the footer: "41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K)" (what was not measured is
/// left out, so a session from before says nothing here).
pub fn speed_parts(u: &Usage) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(t) = u.tok_s.filter(|t| *t > 0.0) {
        parts.push(speed_words(t));
    }
    if let Some(f) = u.first_ms {
        parts.push(format!("first token {}", short_time(f)));
    }
    let (time, count) = (u.think_ms.unwrap_or(0), u.think_tokens.unwrap_or(0));
    if time > 0 || count > 0 {
        let mut said = vec!["thinking".to_string()];
        if time > 0 {
            said.push(short_time(time));
        }
        if count > 0 {
            said.push(format!("({})", tokens(count)));
        }
        parts.push(said.join(" "));
    }
    parts
}

/// What the speed was measured over, for the tooltip: "41 tok/s over 10 s of writing (410 tokens); the first token
/// took 0.8 s on average". None when nothing was measured.
pub fn speed_tip(u: &Usage) -> Option<String> {
    let mut parts = Vec::new();
    if let (Some(t), Some(ms), Some(n)) = (u.tok_s, u.gen_ms.filter(|m| *m > 0), u.gen_tokens.filter(|n| *n > 0)) {
        parts.push(format!("{} over {} of writing ({} tokens)", speed_words(t), short_time(ms), thousands(n)));
    }
    if let Some(f) = u.first_ms {
        parts.push(format!("the first token took {} on average", short_time(f)));
    }
    if let Some(r) = u.retries.filter(|r| *r > 0) {
        parts.push(format!("{r} {} again", if r == 1 { "try" } else { "tries" }));
    }
    let said = parts.join("; ");
    let mut chars = said.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect())
}

/// The footer's tooltip: where the time went, the speed, the tokens exactly, then the cost, whose end a narrow chat
/// cuts off the footer itself.
pub fn footer_tip(u: &Usage) -> String {
    let tokens = (u.prompt + u.completion > 0).then(|| usage_tip(u));
    let money = u.cost.map(|c| {
        let part = if u.cost_approx { " (some of it is an estimate)" } else { "" };
        format!("Cost {}{part}", cost(c, &u.currency.label(), u.cost_approx))
    });
    time_tip(u).into_iter().chain(speed_tip(u)).chain(tokens).chain(money).collect::<Vec<_>>().join("\n")
}

/// A cost with its currency: "$0.012", "$1.25", "0.012 EUR", "~$0.000125" (`~`: some of it is an estimate). A sign goes
/// before the amount, a word after it; an amount too small for three digits is said with six.
pub fn cost(c: f64, currency: &str, approx: bool) -> String {
    let number = match c {
        _ if c >= 1.0 => format!("{c:.2}"),
        _ if c >= 0.01 || c == 0.0 => format!("{c:.3}"),
        _ => {
            let n = format!("{c:.6}");
            let short = n.trim_end_matches('0');
            n[..short.len().max("0.000".len())].to_string()
        }
    };
    let about = if approx { "~" } else { "" };
    if currency.chars().next().is_some_and(char::is_alphabetic) {
        format!("{about}{number} {currency}")
    } else {
        format!("{about}{currency}{number}")
    }
}

/// The footer's line after the copy button: "model · 12 s · 41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K) ·
/// 8.6K in (73% cached) · 1.2K out · $0.012".
pub fn footer_line(model: &str, u: &Usage) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !model.is_empty() {
        parts.push(model.to_string());
    }
    if u.ms > 0 {
        parts.push(duration(u.ms));
    }
    parts.extend(speed_parts(u));
    if u.prompt + u.completion > 0 {
        parts.push(usage_line(u));
    }
    if let Some(c) = u.cost {
        parts.push(cost(c, &u.currency.label(), u.cost_approx));
    }
    parts.join(" \u{b7} ")
}

/// How often the thinking's seconds are looked at (they are set only when they change).
const TICK: Duration = Duration::from_millis(250);

/// A thinking text's paragraphs (its pieces between blank lines, trimmed), read again as it streams from the
/// paragraph being written on, those before it being settled. Each has a number that changes when its words do, so
/// a word streamed lays out its own paragraph and not those before it.
#[derive(Default)]
struct Paragraphs {
    /// The text read last.
    text: String,
    /// Where its last paragraph begins.
    last: usize,
    words: Vec<String>,
    marks: Vec<u64>,
    next: u64,
    /// How many bytes were split (for the tests).
    #[cfg(test)]
    split: usize,
}

impl Paragraphs {
    /// The text as it is now read: each paragraph's number.
    fn read(&mut self, r: &str) -> Vec<u64> {
        if r.starts_with(self.text.as_str()) {
            self.text.push_str(&r[self.text.len()..]);
        } else {
            // Another text than the one before grown: read whole, under numbers not given before.
            self.text = r.to_string();
            self.last = 0;
            self.words.clear();
            self.marks.clear();
        }
        let tail = &r[self.last..];
        #[cfg(test)]
        {
            self.split += tail.len();
        }
        // Split as `str::split` does, from the last paragraph's beginning (where a blank line before it ended).
        let mut pieces = Vec::new();
        let mut start = 0;
        for (at, _) in tail.match_indices("\n\n") {
            pieces.push(start..at);
            start = at + 2;
        }
        pieces.push(start..tail.len());
        let from = self.words.len().saturating_sub(1);
        for (k, piece) in pieces.iter().enumerate() {
            let words = tail[piece.clone()].trim();
            match self.words.get_mut(from + k) {
                Some(w) if w == words => {}
                Some(w) => {
                    w.clear();
                    w.push_str(words);
                    self.next += 1;
                    self.marks[from + k] = self.next;
                }
                None => {
                    self.words.push(words.to_string());
                    self.next += 1;
                    self.marks.push(self.next);
                }
            }
        }
        self.last += start;
        self.marks.clone()
    }
}

/// The answer's thinking: hidden while it has none. One row whose title ticks while the model thinks; a click opens
/// it to its words (the newest in view while it thinks) and folds it again.
fn thinking(ui: Ui, send: Send, answer: Answer) -> impl IntoView {
    let t = ui.colors;
    let Answer { reasoning, thought, .. } = answer;
    let has = create_memo(move |_| reasoning.with(|r| !r.is_empty()));
    let now = create_memo(move |_| has.get() && thought.with(Option::is_none) && ui.running.get());
    // The view's own signals, gone with it (a step is built again when it is let go and drawn again): its timer,
    // still pending then, finds them gone and stops.
    let secs = create_rw_signal(0u64);
    let generation = create_rw_signal(0u64);
    let skipped = create_rw_signal(false);
    let open = create_rw_signal(false);
    // How long it thought before in this turn, and since when it thinks now.
    let before = Rc::new(Cell::new(0u64));
    let since = Rc::new(Cell::new(Instant::now()));
    {
        let (before, since) = (before.clone(), since.clone());
        create_effect(move |was: Option<bool>| {
            let thinks = now.get();
            if let Some(t) = thought.get_untracked() {
                before.set(t.ms);
            }
            if thinks && was != Some(true) {
                since.set(Instant::now());
                generation.update(|g| *g += 1);
                let ms = before.get();
                secs.set(ms / 1000);
                tick(secs, generation, generation.get_untracked(), now, ms, since.get());
            }
            thinks
        });
    }
    let title = create_memo(move |_| match thought.get() {
        Some(t) if !now.get() => thought_title(t),
        _ if skipped.get() => "Answering now\u{2026}".into(),
        _ => thinking_title(secs.get()),
    });
    // Folded, while it thinks too: one row that ticks, opened on a click.
    let shown = create_memo(move |_| open.get());
    let skip = control(t, label(|| "Skip thinking"), move || {
        skipped.set(true);
        send(json!({"type": "skip"}));
    })
    .style(move |s| {
        let c = t.get();
        s.font_size(11.0)
            .padding_horiz(8.0)
            .padding_vert(1.0)
            .border(1.0)
            .border_radius(look::R_XL)
            .border_color(c.widget_border)
            .color(c.fg)
            .cursor(CursorStyle::Pointer)
            .hover(|s| s.background(c.toolbar_hover))
            .apply_if(!now.get() || skipped.get(), |s| s.hide())
    });
    let head = h_stack((
        dyn_container(move || shown.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 14.0)),
        label(move || title.get()).style(|s| s.flex_shrink(1.0_f32).min_width(0.0).text_ellipsis()),
        empty().style(|s| s.flex_grow(1.0_f32)),
        skip,
    ));
    let head = control(t, head, move || open.update(|o| *o = !*o))
        .style(move |s| look::quiet_row(s, &t.get()).gap(4.0).width_full().min_width(0.0));
    // Its words a paragraph a view, so a word streamed lays out its own paragraph again and not those before.
    let split = Rc::new(std::cell::RefCell::new(Paragraphs::default()));
    let marks = {
        let split = split.clone();
        create_memo(move |_| reasoning.with(|r| split.borrow_mut().read(r)))
    };
    let paragraphs = create_memo(move |_| marks.with(Vec::len));
    let paragraph = move |n: usize| {
        let mark = create_memo(move |_| marks.with(|m| m.get(n).copied()));
        let split = split.clone();
        let words = create_memo(move |_| {
            mark.with(|_| ());
            split.borrow().words.get(n).cloned().unwrap_or_default()
        });
        // On the right when its first strong letter is, each of its lines laid out by its own words (drawn again
        // only when whether it has a right-to-left line changes).
        let rtl = create_memo(move |_| words.with(|w| crate::bidi::rtl(w)));
        let mixed = create_memo(move |_| words.with(|w| crate::bidi::any_rtl_line(w)));
        let look = move || crate::bidi::Look { size: 13.0, line_height: 1.5, color: t.get().desc };
        dyn_container(
            move || mixed.get(),
            move |_| {
                crate::bidi::lines(move || words.get(), look)
                    .style(|s| s.text_overflow(TextOverflow::Wrap).min_width(0.0).flex_shrink(1.0_f32))
            },
        )
        .style(move |s| crate::bidi::stand(s.width_full().min_width(0.0), rtl.get()))
    };
    let words = dyn_stack(move || 0..paragraphs.get(), |n| *n, paragraph)
        .style(|s| s.flex_col().gap(8.0).width_full().min_width(0.0));
    let body = scroll(words)
        .scroll_to_percent(move || {
            // The newest words in view while it thinks.
            reasoning.with(|r| r.len());
            if now.get_untracked() { 100.0 } else { 0.0 }
        })
        .style(move |s| {
            let c = t.get();
            s.max_height(240.0)
                .width_full()
                .min_width(0.0)
                .margin_left(7.0)
                .padding_left(12.0)
                .border_left(1.0)
                .border_color(c.widget_border)
                .font_size(13.0)
                .color(c.desc)
                .apply_if(!shown.get(), |s| s.hide())
        });
    v_stack((head, body))
        .style(move |s| s.gap(4.0).width_full().min_width(0.0).margin_bottom(8.0).apply_if(!has.get(), |s| s.hide()))
}

/// The thinking's seconds, moved on while it thinks and this round of it is the newest, and while its view is (its
/// signals not gone with it).
fn tick(
    secs: RwSignal<u64>,
    generation: RwSignal<u64>,
    g: u64,
    now: floem::reactive::Memo<bool>,
    before: u64,
    since: Instant,
) {
    exec_after(TICK, move |_| {
        if generation.try_get_untracked() != Some(g) || now.try_get_untracked() != Some(true) {
            return;
        }
        let s = (before + since.elapsed().as_millis() as u64) / 1000;
        if secs.get_untracked() != s {
            secs.set(s);
        }
        tick(secs, generation, g, now, before, since);
    });
}

/// Under a finished answer, in one row drawn while the pointer is over the answer or the keys are on the row (its
/// room always kept, so the thread does not move), or while it was rated: copy it (all its steps' words), the
/// thumbs, and an info icon whose tooltip says the model, the time, the tokens and the cost (the time's parts and the
/// exact tokens under them). Hidden until its turn has ended, and on all but its last step (the one its turn's usage is
/// set on), a step of calls only too.
fn footer(ui: Ui, send: Send, id: u64, answer: Answer) -> impl IntoView {
    let t = ui.colors;
    let Answer { text, usage, model, .. } = answer;
    let unsaid = move || usage.with(Option::is_none);
    // The view's own: set once it is gone (its timer), it is set no more.
    let copied = create_rw_signal(false);
    // One memo a footer: the pointer moving over the thread flips it, not each glyph's style.
    let lit = create_memo(move |_| super::actions::seen(ui, id) || copied.get());
    let lit = move || lit.get();
    let thumbs = super::rating::thumbs(ui, send, id, answer, lit);
    let held = thumbs.held;
    // The info icon pressed (the keys' way to read it): the short line stands beside it until pressed again.
    let said = create_rw_signal(false);
    let drawn = create_memo(move |_| lit() || held.get() || said.get());
    let glyph = move |name: &'static str| {
        // Left out, not painted clear, while the row is not drawn (a clear icon is drawn black by one renderer).
        container(icon(name, look::ICON)).style(move |s| s.apply_if(!drawn.get(), |s| s.hide()))
    };
    let action = move |view: floem::AnyView, on: Box<dyn Fn()>| {
        let button = crate::widgets::pressable(view, on).style(move |s| {
            let c = t.get();
            let s = s
                .width(look::H_MD)
                .height(look::H_MD)
                .items_center()
                .justify_center()
                .border_radius(look::R_MD)
                .color(c.icon)
                .cursor(CursorStyle::Pointer)
                .apply_if(drawn.get(), |s| s.hover(|s| s.background(c.toolbar_hover)));
            look::focus_ring(s, &c)
        });
        super::actions::keyed(ui, id, button)
    };
    let copy_glyph = dyn_container(move || if copied.get() { "check" } else { "copy" }, glyph).into_any();
    let copy = action(
        copy_glyph,
        Box::new(move || {
            let words = ui.items.with_untracked(|l| super::thread::answer_words(l, id));
            let _ = floem::Clipboard::set_contents(words.unwrap_or_else(|| text.get_untracked()));
            if !copied.get_untracked() {
                copied.set(true);
                exec_after(Duration::from_millis(1500), move |_| copied.set(false));
            }
        }),
    );
    let copy = tooltip(copy, move || label(move || if copied.get() { "Copied" } else { "Copy" }))
        .style(move |s| s.apply_if(unsaid(), |s| s.hide()));
    // What the turn took: the model's name and the short line, then where the time went and the exact tokens.
    let tip = create_memo(move |_| {
        usage
            .get()
            .map(|u| {
                let line = model.with(|m| footer_line(m, &u));
                let more = footer_tip(&u);
                if more.is_empty() { line } else { format!("{line}\n{more}") }
            })
            .unwrap_or_default()
    });
    // The glyph in a box of its own, as copy's and the thumbs': the button itself is never hidden, so Tab reaches it
    // while the row is not drawn (a hidden view takes no keys).
    let info = action(container(glyph("info")).into_any(), Box::new(move || said.update(|s| *s = !*s)));
    let info = tooltip(info, move || label(move || tip.get()))
        .style(move |s| s.apply_if(unsaid() || tip.with(String::is_empty), |s| s.hide()));
    let line = create_memo(move |_| usage.get().map(|u| model.with(|m| footer_line(m, &u))).unwrap_or_default());
    let line = label(move || line.get()).style(move |s| {
        s.text_ellipsis()
            .min_width(0.0)
            .flex_shrink(1.0_f32)
            .margin_left(look::GAP_SM)
            .font_size(look::TEXT_SM)
            .apply_if(!said.get() || unsaid(), |s| s.hide())
    });
    let shown = thumbs.shown;
    let row = h_stack((copy, thumbs.row, info, line))
        .style(move |s| s.gap(2.0).items_center().height(look::H_MD).width_full().min_width(0.0).color(t.get().desc));
    v_stack((row, thumbs.more)).style(move |s| {
        s.margin_top(look::GAP_SM)
            .gap(look::GAP_SM)
            .width_full()
            .min_width(0.0)
            .apply_if(unsaid() && !shown.get(), |s| s.hide())
    })
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn streamed_thinking_is_split_from_the_paragraph_being_written_and_marks_only_that_one_changed() {
        let all: String = (0..100).map(|n| format!("Thinking step {n}: weigh the options again.\n\n")).collect();
        let mut split = Paragraphs::default();
        let mut marks: Vec<u64> = Vec::new();
        let mut end = 0;
        let mut pieces = 0;
        let mut spent = std::time::Duration::ZERO;
        let mut most_changed = 0;
        while end < all.len() {
            end = (end + 9).min(all.len());
            let clock = std::time::Instant::now();
            let now = split.read(&all[..end]);
            spent += clock.elapsed();
            let words: Vec<&str> = all[..end].split("\n\n").map(str::trim).collect();
            assert_eq!(split.words, words, "at {end}");
            // Only the paragraph written on (and one begun after it) has a new mark.
            let changed = now.iter().zip(&marks).filter(|(a, b)| a != b).count() + now.len() - marks.len();
            most_changed = most_changed.max(changed);
            marks = now;
            pieces += 1;
        }
        println!(
            "thinking of {} bytes streamed in {pieces} pieces: {} bytes split, in {spent:?}, at most \
             {most_changed} paragraphs marked changed",
            all.len(),
            split.split
        );
        assert!(most_changed <= 2, "{most_changed} paragraphs marked changed at once");
        // Each piece splits the paragraph being written on, not the whole text again: some 3 to 4 times the text
        // (a paragraph is split again for each piece written on it), where splitting it whole for each paragraph's
        // view each time is tens of thousands of times.
        assert!(split.split < all.len() * 4, "{} bytes split for a text of {}", split.split, all.len());
        // Another text than the one before grown: read whole, every paragraph marked anew.
        let old = split.read("a\n\nb");
        assert_eq!(split.words, ["a", "b"]);
        assert!(old.iter().all(|m| !marks.contains(m)));
    }

    #[test]
    fn times_and_thinking_titles_read_as_the_chat_says_them() {
        assert_eq!(duration(12_000), "12 s");
        assert_eq!(duration(400), "1 s");
        assert_eq!(duration(125_000), "2 min 5 s");
        assert_eq!(thinking_title(12), "Thinking\u{2026} 12 s");
        assert_eq!(thought_title(Thought { ms: 12_000, cut_short: false }), "Thought for 12 s");
        assert_eq!(thought_title(Thought { ms: 3_200, cut_short: true }), "Thought for 4 s, cut short");
        assert_eq!(thought_title(Thought::default()), "Thought process");
    }

    #[test]
    fn tokens_are_short_in_the_footer_and_exact_in_its_tooltip() {
        assert_eq!(
            (tokens(950), tokens(8_600), tokens(12_400), tokens(1_000), tokens(1_230_000)),
            ("950".into(), "8.6K".into(), "12K".into(), "1K".into(), "1.2M".into())
        );
        let u = Usage {
            prompt: 8_600,
            cached: 6_278,
            completion: 1_200,
            ms: 12_000,
            cost: Some(0.012),
            ..Usage::default()
        };
        assert_eq!(usage_line(&u), "8.6K in (73% cached) \u{b7} 1.2K out");
        assert_eq!(usage_tip(&u), "8,600 tokens in, 6,278 of them cached; 1,200 tokens out");
        assert_eq!(
            footer_line("qwen", &u),
            "qwen \u{b7} 12 s \u{b7} 8.6K in (73% cached) \u{b7} 1.2K out \u{b7} $0.012"
        );
        // Nothing cached, no cost, nothing read: each left out.
        let none = Usage::default();
        assert_eq!(usage_line(&none), "0 in \u{b7} 0 out");
        assert_eq!(footer_line("", &none), "");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(cost(1.254, "$", false), "$1.25");
        assert_eq!(cost(0.0123, "EUR", false), "0.012 EUR");
        assert_eq!((cost(0.000125, "$", true), cost(0.002, "$", false)), ("~$0.000125".into(), "$0.002".into()));
        assert_eq!(cost(0.0, "\u{20ac}", false), "\u{20ac}0.000");
        let kept = serde_json::json!({"cost": 0.5, "currency": "EUR", "cost_approx": true});
        assert_eq!(footer_line("", &Usage::from_json(&kept).expect("usage")), "~0.500 EUR");
        assert_eq!(footer_tip(&none), "");
        let kept = Usage::from_json(&kept).expect("usage");
        assert_eq!(footer_tip(&kept), "Cost ~0.500 EUR (some of it is an estimate)");
    }

    #[test]
    fn the_footers_tooltip_says_the_models_time_the_calls_and_the_wait_for_the_person_apart() {
        let u = Usage {
            prompt: 900,
            completion: 40,
            ms: 65_000,
            tools_ms: Some(20_000),
            wait_ms: Some(5_000),
            ..Usage::default()
        };
        assert_eq!(
            time_tip(&u).as_deref(),
            Some("Took 1 min 5 s: 1 min 0 s of work (the model 40 s, the calls 20 s) and 5 s waiting for you")
        );
        assert_eq!(footer_tip(&u), format!("{}\n900 tokens in; 40 tokens out", time_tip(&u).expect("time")));
        // The footer says the whole time, the wait in it.
        assert_eq!(footer_line("qwen", &u), "qwen \u{b7} 1 min 5 s \u{b7} 900 in \u{b7} 40 out");
        // The parts in whole seconds add up to the whole.
        let waited = Usage { ms: 28_400, wait_ms: Some(27_900), ..Usage::default() };
        assert_eq!(
            time_tip(&waited).as_deref(),
            Some("Took 29 s: 1 s of work (the model 1 s) and 28 s waiting for you")
        );
        // A call of some milliseconds is a second of the work, not one more.
        let quick = Usage { ms: 80_000, tools_ms: Some(3), wait_ms: Some(47_000), ..Usage::default() };
        assert_eq!(
            time_tip(&quick).as_deref(),
            Some("Took 1 min 20 s: 33 s of work (the model 32 s, the calls 1 s) and 47 s waiting for you")
        );
        // Under a second of work and a wait: the whole second is one side's, and the parts still add up.
        let brief = Usage { ms: 900, tools_ms: Some(0), wait_ms: Some(500), ..Usage::default() };
        assert_eq!(time_tip(&brief).as_deref(), Some("Took 1 s: the model 1 s"));
        let alone = Usage { ms: 12_000, tools_ms: Some(0), wait_ms: Some(0), ..Usage::default() };
        assert_eq!(footer_tip(&alone), "Took 12 s: the model 12 s");
        assert_eq!(footer_line("", &alone), "12 s");
        // A turn of the terminal's: its parts not measured, the whole alone.
        assert_eq!(footer_tip(&Usage { ms: 12_000, ..Usage::default() }), "Took 12 s");
        assert_eq!(time_tip(&Usage::default()), None);
    }

    #[test]
    fn the_footer_says_the_speed_where_it_was_measured_and_nothing_where_it_was_not() {
        let u = Usage {
            prompt: 8_600,
            cached: 6_278,
            completion: 1_200,
            ms: 12_000,
            tok_s: Some(41.0),
            first_ms: Some(800),
            think_ms: Some(3_200),
            think_tokens: Some(1_100),
            gen_ms: Some(10_000),
            gen_tokens: Some(410),
            ..Usage::default()
        };
        assert_eq!(
            footer_line("qwen", &u),
            "qwen \u{b7} 12 s \u{b7} 41 tok/s \u{b7} first token 0.8 s \u{b7} thinking 3.2 s (1.1K) \u{b7} 8.6K in (73% cached) \u{b7} 1.2K out"
        );
        assert_eq!(
            speed_tip(&u).as_deref(),
            Some("41 tok/s over 10 s of writing (410 tokens); the first token took 0.8 s on average")
        );
        assert!(footer_tip(&u).contains("41 tok/s over 10 s"));
        // Sessions from before, and turns that measured nothing: as the footer was.
        let before = Usage { prompt: 900, completion: 40, ms: 65_000, ..Usage::default() };
        assert_eq!(footer_line("qwen", &before), "qwen \u{b7} 1 min 5 s \u{b7} 900 in \u{b7} 40 out");
        assert_eq!(speed_tip(&before), None);
        // Each part alone.
        assert_eq!(footer_line("", &Usage { first_ms: Some(12_000), ..Usage::default() }), "first token 12 s");
        assert_eq!(footer_line("", &Usage { think_tokens: Some(500), ..Usage::default() }), "thinking (500)");
        assert_eq!(footer_line("", &Usage { think_ms: Some(400), ..Usage::default() }), "thinking 0.4 s");
        assert_eq!(speed_words(3.46), "3.5 tok/s");
        assert_eq!(speed_words(9.96), "10 tok/s");
        assert_eq!(speed_words(120.4), "120 tok/s");
        assert_eq!(speed_tip(&Usage { retries: Some(2), ..Usage::default() }).as_deref(), Some("2 tries again"));
    }

    #[test]
    fn golden_footers_for_the_edge_cases_of_the_measuring() {
        // A cached answer: no first token, no speed.
        let cached = Usage { prompt: 900, cached: 900, completion: 50, ms: 40, ..Usage::default() };
        assert_eq!(footer_line("qwen", &cached), "qwen \u{b7} 1 s \u{b7} 900 in (100% cached) \u{b7} 50 out");
        assert!(speed_parts(&cached).is_empty());
        // A provider that counts no reasoning tokens: the thinking time is said, no tokens of it.
        let no_count = Usage {
            prompt: 10,
            completion: 99,
            ms: 9_000,
            first_ms: Some(400),
            tok_s: Some(12.34),
            think_ms: Some(2_500),
            gen_ms: Some(8_000),
            gen_tokens: Some(99),
            ..Usage::default()
        };
        assert_eq!(
            footer_line("glm", &no_count),
            "glm \u{b7} 9 s \u{b7} 12 tok/s \u{b7} first token 0.4 s \u{b7} thinking 2.5 s \u{b7} 10 in \u{b7} 99 out"
        );
        // A speed under ten has a decimal; retries are in the tooltip, not the footer.
        assert_eq!(
            footer_line("m", &Usage { tok_s: Some(0.5), completion: 1, ..Usage::default() }),
            "m \u{b7} 0.5 tok/s \u{b7} 0 in \u{b7} 1 out"
        );
        let tries = Usage {
            retries: Some(2),
            tok_s: Some(20.0),
            gen_ms: Some(4_000),
            gen_tokens: Some(80),
            first_ms: Some(900),
            ..Usage::default()
        };
        assert!(!footer_line("m", &tries).contains("tries"));
        assert_eq!(
            speed_tip(&tries).as_deref(),
            Some("20 tok/s over 4.0 s of writing (80 tokens); the first token took 0.9 s on average; 2 tries again")
        );
    }

    /// The last answer's thinking, how long it took, and its footer's line.
    fn last(ui: Ui) -> (String, Option<Thought>, String) {
        let a = last_answer(ui).expect("an answer");
        let line = a.usage.get_untracked().map(|u| footer_line(&a.model.get_untracked(), &u)).unwrap_or_default();
        (a.reasoning.get_untracked(), a.thought.get_untracked(), line)
    }

    #[test]
    fn a_turn_stopped_after_it_read_a_message_keeps_its_time_under_its_last_answer_as_read_again() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Looking."}));
        take(json!({"type": "queued", "id": "w1", "text": "and the tests"}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "took_in", "id": "w1", "q": 1, "text": "and the tests"}));
        take(json!({"type": "turn_end", "ok": false, "stopped": true, "usage": {"ms": 12_000}}));
        let l = ui.items.get_untracked();
        let used = l.iter().find_map(|i| match &i.kind {
            Kind::Assistant(a) => a.usage.get_untracked().map(|u| u.ms),
            _ => None,
        });
        assert_eq!(used, Some(12_000), "under the answer, as the driver keeps it");
        assert!(matches!(&l[l.len() - 1].kind, Kind::Notice(t) if t == "Stopped."), "the footer says the time");
    }

    #[test]
    fn a_skipped_thinking_ends_in_its_own_answer_with_no_notice_between() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "reasoning", "delta": "Let me weigh"}));
        take(json!({"type": "notice", "text": "Thinking skipped: the model answers now."}));
        take(json!({"type": "thought", "ms": 2_000, "cut_short": true}));
        take(json!({"type": "text", "delta": "Hello."}));
        let answers = ui.items.with_untracked(|l| l.iter().filter(|i| !matches!(i.kind, Kind::User(_))).count());
        assert_eq!(answers, 1, "one answer, no notice");
        assert_eq!(last(ui).1.map(thought_title).as_deref(), Some("Thought for 2 s, cut short"));
    }

    #[test]
    fn a_message_sent_while_it_thinks_waits_under_the_step_whose_thinking_goes_on_and_ends() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "reasoning", "delta": "Let me "}));
        take(json!({"type": "queued", "id": "w1", "text": "and the tests"}));
        take(json!({"type": "reasoning", "delta": "weigh."}));
        take(json!({"type": "thought", "ms": 1_000, "cut_short": false}));
        let thoughts: Vec<Option<Thought>> = ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match i.kind {
                    Kind::Assistant(a) => Some(a.thought.get_untracked()),
                    _ => None,
                })
                .collect()
        });
        let done = Some(Thought { ms: 1_000, cut_short: false });
        assert_eq!(thoughts, [done], "one step, its thinking ended, the bubble under it");
    }

    #[test]
    fn a_streamed_answer_thinks_then_ends_with_the_footer_its_thread_read_again_shows() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "reasoning", "delta": "Say it "}));
        take(json!({"type": "reasoning", "delta": "kindly."}));
        assert_eq!(last(ui).1, None, "thinking still");
        take(json!({"type": "thought", "ms": 2_400, "cut_short": true}));
        take(json!({"type": "text", "delta": "Hello."}));
        let usage = json!({"prompt": 8_600, "cached": 6_278, "completion": 1_200, "ms": 12_000, "model": "qwen"});
        take(json!({"type": "turn_end", "ok": true, "ms": 12_000, "model": "qwen", "usage": usage}));
        let live = last(ui);
        assert_eq!(live.0, "Say it kindly.");
        assert_eq!(live.1.map(thought_title).as_deref(), Some("Thought for 3 s, cut short"));
        assert_eq!(live.2, "qwen \u{b7} 12 s \u{b7} 8.6K in (73% cached) \u{b7} 1.2K out");
        // The same answer as the session kept it: its thinking ended, with no time, and the same footer.
        take(json!({"type": "state", "messages": [
            {"role": "user", "text": "hi", "q": 1},
            {"role": "assistant", "text": "Hello.", "reasoning": "Say it kindly.", "usage": usage},
        ]}));
        let again = last(ui);
        assert_eq!((again.0.as_str(), again.1.map(thought_title)), ("Say it kindly.", Some("Thought process".into())));
        assert_eq!(again.2, live.2);
    }

    #[test]
    fn thinking_again_after_a_call_goes_on_under_the_same_block() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "reasoning", "delta": "First."}));
        take(json!({"type": "thought", "ms": 1_000, "cut_short": false}));
        take(json!({"type": "reasoning", "delta": "Then."}));
        assert_eq!(last(ui).0, "First.\n\nThen.");
        assert_eq!(last(ui).1, None);
        // A failed turn that never said the thinking ended folds it all the same, with no footer.
        take(json!({"type": "turn_end", "ok": false, "error": "no"}));
        assert_eq!(last(ui).1, Some(Thought { ms: 0, cut_short: true }));
        assert_eq!(last(ui).2, "");
    }

    /// The thread's lines that are not a request nor an answer.
    fn lines(ui: Ui) -> Vec<String> {
        ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match &i.kind {
                    Kind::Notice(t) => Some(format!("notice: {t}")),
                    Kind::Error(t) => Some(format!("error: {t}")),
                    _ => None,
                })
                .collect()
        })
    }

    #[test]
    fn a_stopped_or_failed_turn_shows_its_time_under_its_last_step_or_on_its_end_line() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        // Stopped after a step of calls only: the footer under it says the time.
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "turn_start", "at": 1}));
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "a.rs"}));
        take(json!({"type": "step_end"}));
        let used = json!({"prompt": 0, "completion": 0, "ms": 7_000, "tools_ms": 6_000, "wait_ms": 0, "model": "qwen"});
        take(json!({"type": "turn_end", "ok": false, "stopped": true, "ms": 7_000, "usage": used}));
        assert_eq!(last(ui).2, "qwen \u{b7} 7 s");
        assert_eq!(lines(ui), ["notice: Stopped."]);
        // Failed before the model said anything: the line says how long it took.
        take(json!({"type": "user", "text": "again", "q": 2}));
        take(json!({"type": "turn_start", "at": 2}));
        take(json!({"type": "turn_end", "ok": false, "error": "The gateway said 500.", "ms": 3_000,
                    "usage": {"ms": 3_000}}));
        assert_eq!(lines(ui), ["notice: Stopped.", "error: The gateway said 500. (after 3 s)"]);
        take(json!({"type": "user", "text": "and again", "q": 3}));
        take(json!({"type": "turn_end", "ok": false, "stopped": true, "ms": 900}));
        assert_eq!(lines(ui).last().map(String::as_str), Some("notice: Stopped after 1 s."));
    }
}
