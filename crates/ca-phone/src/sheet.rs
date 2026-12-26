//! The Allow sheet: its words made from the question's string and nothing else, the bytes to be signed made from the
//! same string, and what follows when it is pressed.
//!
//! What holds here, and is what a yes rests on:
//!
//! - **One number, one question.** What a sheet asks never changes under its number: the string, the words made of it
//!   and the bytes that are signed are one [`Question`], put there when the sheet is drawn. Another string under the
//!   same id ends it. Only how far the answer is changes under a number, which is why the shell may keep a press then.
//!   A sheet is never put in the place of another question's that the person has open.
//! - **Read before it is allowed.** A question's sheet comes without Allow and has it a moment later ([`READ`]). The
//!   page may ask for a sheet whenever it likes, and may end the question that is read by stopping its turn: a finger
//!   on its way to the Allow of the one before must not meet the Allow of this one.
//! - **Signed only from a press.** The keystore is asked as the direct work of an Allow just pressed on the open sheet,
//!   once for each press. A press that cannot be used now is spent: the sheet gets a new number, and nothing is
//!   signed for it later. The keystore is asked before the sheet is drawn as `signing`, so that a shell which takes a
//!   press back with every drawing gives it all the same.
//! - **Said only where it was signed for.** The text has the line's random number in it. A signature that comes after
//!   its line, its sheet, the right to answer or the open app is gone is dropped, and nothing is said again by itself.
//! - **"Taken" is the computer's word** (`answered`, yes, by this phone) for a yes that went out on that line, and
//!   nothing else's.
//!
//! All of it is under the line's lock ([`State`]), and so is what is told to the shell: no two of these cross.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::line::{ANSWER, LineError, State};
use crate::wire::code::Code;
use crate::wire::texts;
use crate::{Core, Key, No, line, list, pair, words};

mod question;
pub(crate) use question::Question;

/// How long a sheet that is over says so before it closes.
const TOLD: Duration = Duration::from_secs(3);
/// How long a question's sheet is there before it can be allowed.
const READ: Duration = Duration::from_secs(1);
/// The questions that are remembered: enough to show the last ones while the computer is away.
const KEPT: usize = 8;

/// What the open sheet is about.
pub(crate) enum Open {
    Pair(Box<Code>),
    Ask(Box<Ask>),
}

/// A question's sheet.
pub(crate) struct Ask {
    of: Arc<Question>,
    how: How,
    /// The number the answer had on the line, and until when it is waited for.
    n: u64,
    until: Option<Instant>,
    /// From when on it can be allowed: a moment after its words were first there.
    ready: Instant,
    /// What the shell was told last.
    told: Value,
}

#[derive(Debug, PartialEq)]
enum How {
    /// Allow and Deny can be pressed.
    Open,
    /// The person is asked for the fingerprint.
    Signing,
    /// It is on the line: a yes, or a no.
    Sent { yes: bool },
    /// It is not known to have come about, and can be pressed again.
    NotSent(String),
    /// Nothing more comes of this sheet: the computer took this phone's yes, or it is over in another way.
    Settled { taken: bool, text: String },
}

/// The next sheet's number. The process counts and not the engine's parts: they start anew after a fault, and a number
/// that was used twice could take an old press for a new sheet's.
pub(crate) fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What the page is told of a question: that there is one, and nothing to answer it with.
pub(crate) fn to_page(q: &Question, row: &str) -> Value {
    let mut m = json!({"type": "phone_ask", "row": row, "id": q.id, "tool": q.words.tool});
    for (k, v) in [("subject", &q.words.subject), ("title", &q.words.asks)] {
        if let Some(v) = v {
            m[k] = json!(v);
        }
    }
    if q.words.cut {
        m["cut"] = json!(true);
    }
    m
}

// ---- how the sheet stands ----

/// Why nothing can be answered now; with `yes`, why it cannot be allowed.
fn not_now(state: &State, q: &Question, yes: bool) -> Option<String> {
    let name = state.name_of(&q.of);
    let Some(up) = state.way().filter(|u| u.of == q.of) else { return Some(words::line::away_now(&name)) };
    if !up.can.iter().any(|c| c == "answer") {
        return Some(words::line::no_answers(&name));
    }
    // A right holds those before it, and the computer names them all; one that names its highest alone means the same.
    if !up.rights.iter().any(|r| r == "answer" || r == "work") {
        return Some(words::line::no_right(&name));
    }
    if up.line != q.line {
        return Some(words::line::asking_again(&name));
    }
    if yes {
        if let Some(never) = q.words.never {
            return Some(never.into());
        }
        if state.keys.as_ref().is_none_or(|k| k.yes.is_none()) {
            return Some(words::line::NO_YES_KEY.into());
        }
    }
    None
}

/// The sheet as things stand, told to the shell when it is not what it was told last. The question's words are those of
/// its string, always.
fn draw(core: &Core, state: &mut State) {
    let Some((number, Open::Ask(ask))) = &state.open else { return };
    let q = &ask.of;
    let not_now = || not_now(state, q, true);
    let name = || state.name_of(&q.of);
    let read = Instant::now() >= ask.ready;
    let (word, allow, text) = match &ask.how {
        How::Open => match not_now() {
            Some(why) => ("open", false, why),
            None if !read => ("open", false, words::line::READ_FIRST.into()),
            None => ("open", true, String::new()),
        },
        How::NotSent(why_not) => match not_now() {
            Some(why) => ("not_sent", false, format!("{why_not} {why}")),
            None => ("not_sent", read, why_not.clone()),
        },
        How::Signing => ("signing", false, words::line::SIGNING.into()),
        How::Sent { yes: true } => ("sent", false, words::line::sent(&name())),
        How::Sent { yes: false } => ("sent", false, words::line::sent_no(&name())),
        How::Settled { taken: true, text } => ("taken", false, text.clone()),
        How::Settled { taken: false, text } => ("elsewhere", false, text.clone()),
    };
    let mut m = q.words.sheet();
    (m["sheet"], m["allow"], m["state"], m["text"]) = (json!(number), json!(allow), json!(word), json!(text));
    if ask.told != m {
        core.calls.shell(&m);
        if let Some((_, Open::Ask(ask))) = &mut state.open {
            ask.told = m;
        }
    }
}

/// The same question under a new number: whatever was pressed on the old one is worth nothing any more.
fn anew(core: &Core, state: &mut State) {
    if let Some((n, Open::Ask(ask))) = &mut state.open {
        *n = number();
        ask.told = Value::Null;
    }
    draw(core, state);
}

fn show(core: &Arc<Core>, state: &mut State, q: Arc<Question>) {
    let ready = Instant::now() + READ;
    let ask = Ask { of: q, how: How::Open, n: 0, until: None, ready, told: Value::Null };
    state.open = Some((number(), Open::Ask(Box::new(ask))));
    draw(core, state);
    // Allow comes by itself once the moment is over, on whatever sheet is open then: each is drawn as it stands.
    let own = core.clone();
    core.run(async move {
        tokio::time::sleep_until(ready).await;
        draw(&own, &mut own.line.held());
    });
}

/// The open sheet of a question, whatever became of it.
fn asks(state: &mut State) -> Option<&mut Ask> {
    match &mut state.open {
        Some((_, Open::Ask(ask))) => Some(ask),
        _ => None,
    }
}

/// The question's sheet that is open closes.
fn end(core: &Core, state: &mut State) {
    if let Some((number, _)) = state.open.take_if(|(_, open)| matches!(open, Open::Ask(_))) {
        core.calls.shell(&json!({"type": "show_sheet_end", "sheet": number}));
    }
}

/// It is over: said on the sheet for a moment, and then the sheet closes.
fn settle(core: &Arc<Core>, state: &mut State, taken: bool, text: String) {
    let Some((number, Open::Ask(ask))) = &mut state.open else { return };
    let number = *number;
    ask.how = How::Settled { taken, text };
    draw(core, state);
    let own = core.clone();
    core.run(async move {
        tokio::time::sleep(TOLD).await;
        let mut state = own.line.held();
        if state.open.as_ref().is_some_and(|(n, _)| *n == number) {
            end(&own, &mut state);
        }
    });
}

// ---- opened, pressed ----

/// The page asks for the sheet of a question (`page_open`, `ask`): it opens a sheet at most.
pub async fn open(core: &Arc<Core>, m: &Value) {
    pair::known(core);
    let session = m["row"].as_str().and_then(|row| line::session_of(core, row));
    let (kept, ticket) = {
        let mut state = core.line.held();
        if state.locked {
            drop(state);
            return core.note(m, words::line::LOCKED);
        }
        // Whatever comes of this one, a question asked for before it opens no sheet any more.
        state.opens += 1;
        let ticket = state.opens;
        let shown = state.shown_id();
        let is = |q: &Question| {
            shown.as_ref() == Some(&q.of)
                && session.as_ref() == Some(&q.session)
                && m["id"].as_str().is_none_or(|id| id == q.id)
        };
        match &state.open {
            Some((_, Open::Pair(_))) => {
                drop(state);
                return core.note(m, words::line::ANOTHER_OPEN);
            }
            Some((_, Open::Ask(ask))) if !matches!(ask.how, How::Settled { .. }) => {
                let (same, waits) = (is(&ask.of), matches!(ask.how, How::Open | How::NotSent(_)));
                if !same {
                    drop(state);
                    // What the person looks at is not taken from under their finger.
                    return core.note(m, words::line::ANOTHER_OPEN);
                }
                if waits {
                    anew(core, &mut state);
                }
                return;
            }
            _ => {}
        }
        let here = state.way().map(|up| up.line);
        let kept = state.asked.iter().rev().find(|q| is(q)).cloned();
        // One that was asked on this very line can be answered as it is; with no line it is shown as it was seen last.
        if let Some(q) = kept.as_ref().filter(|q| here.is_none_or(|line| line == q.line)) {
            return show(core, &mut state, q.clone());
        }
        (kept, ticket)
    };
    let id = m["id"].as_str().map(str::to_string).or_else(|| kept.map(|q| q.id.clone()));
    let Some(session) = session else {
        return core.note(m, &words::line::not_sent(&LineError::NotThere, &core.line.name()));
    };
    let Some(id) = id else { return core.note(m, words::line::NOT_ASKED) };
    let (own, m) = (core.clone(), m.clone());
    core.run(async move {
        let asked = own.line.ask(json!({"type": "phone_question", "session": session, "id": id})).await;
        if let Err(e) = asked {
            let gone = matches!(&e, LineError::Refused(why, _) if why == "gone");
            let text = if gone { words::line::NOT_ASKED.into() } else { words::line::not_sent(&e, &own.line.name()) };
            return own.note(&m, &text);
        }
        // `came` has it by now.
        let mut state = own.line.held();
        let free = !state.locked
            && state.opens == ticket
            && matches!(&state.open, None | Some((_, Open::Ask(_))))
            && asks(&mut state).is_none_or(|ask| matches!(ask.how, How::Settled { .. }));
        let q = state.asked.iter().rev().find(|q| q.is(&session, &id)).cloned();
        if let Some(q) = q.filter(|q| free && state.is_shown(&q.of)) {
            show(&own, &mut state, q);
        }
    });
}

/// The person pressed on sheet number `sheet`: `allow`, `deny` or `close`. One that is not the open sheet answers
/// nothing, and is closed: the engine's parts may have begun anew under it.
pub async fn pressed(core: &Arc<Core>, sheet: u64, press: &str) {
    let mut state = core.line.held();
    match &state.open {
        Some((n, Open::Ask(_))) if *n == sheet => match press {
            "allow" => allow(core, &mut state),
            "deny" => deny(core, &mut state),
            _ => end(core, &mut state),
        },
        Some((n, Open::Pair(_))) if *n == sheet => {
            let Some((_, Open::Pair(code))) = state.open.take() else { return };
            drop(state);
            core.calls.shell(&json!({"type": "show_sheet_end", "sheet": sheet}));
            if press == "allow" {
                pair::begin(core, *code);
            }
        }
        _ => core.calls.shell(&json!({"type": "show_sheet_end", "sheet": sheet})),
    }
}

fn allow(core: &Arc<Core>, state: &mut State) {
    let Some((number, Open::Ask(ask))) = &state.open else { return };
    if !matches!(ask.how, How::Open | How::NotSent(_)) {
        return;
    }
    let (number, q, read) = (*number, ask.of.clone(), Instant::now() >= ask.ready);
    let text = if state.locked || !read || not_now(state, &q, true).is_some() { None } else { bytes(state, &q) };
    let Some(text) = text else { return anew(core, state) };
    let own = core.clone();
    let mut signing: Pin<Box<dyn Future<Output = _> + Send>> =
        Box::pin(async move { own.calls.sign(Key::Yes, number, text).await });
    // The keystore is asked by the first look at it: before the sheet is drawn once more.
    let at_once = signing.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    if let Some(ask) = asks(state) {
        ask.how = How::Signing;
    }
    draw(core, state);
    let own = core.clone();
    core.run(async move {
        let given = match at_once {
            Poll::Ready(given) => given,
            Poll::Pending => signing.await,
        };
        signed(&own, number, &q, given);
    });
}

/// The bytes a yes to this question is over, on the line that is up.
fn bytes(state: &State, q: &Question) -> Option<Vec<u8>> {
    let pin = state.paired.as_ref()?.computers.iter().find(|c| c.id == q.of)?.pin()?;
    let nonce = state.way().filter(|u| u.line == q.line)?.nonce;
    Some(texts::yes(&pin, &nonce, &q.session, &q.id, &q.body))
}

/// The keystore answered, up to two minutes after the press: what stood then is looked at once more.
fn signed(core: &Core, number: u64, q: &Question, given: Result<Vec<u8>, No>) {
    let mut state = core.line.held();
    let waits =
        matches!(&state.open, Some((n, Open::Ask(ask))) if *n == number && ask.how == How::Signing && *ask.of == *q);
    if !waits {
        return;
    }
    let how = match given {
        Ok(sign) => match not_now(&state, q, true) {
            None if !state.locked => match state.answer(q, Some(&sign)) {
                Ok(n) => {
                    if let Some(ask) = asks(&mut state) {
                        (ask.n, ask.until) = (n, Some(Instant::now() + ANSWER));
                    }
                    How::Sent { yes: true }
                }
                Err(_) => How::NotSent(words::line::TRY_AGAIN.into()),
            },
            _ => How::NotSent(words::line::TRY_AGAIN.into()),
        },
        Err(No::Person) => How::NotSent(words::line::NOT_CONFIRMED.into()),
        Err(No::Gone) => How::NotSent(words::line::YES_KEY_GONE.into()),
        Err(No::Fault | No::Late) => How::NotSent(words::line::TRY_AGAIN.into()),
    };
    if let Some(ask) = asks(&mut state) {
        ask.how = how;
    }
    draw(core, &mut state);
}

/// A no needs no fingerprint. Pressed while one is asked for, it takes the Allow back.
fn deny(core: &Core, state: &mut State) {
    let Some(ask) = asks(state) else { return };
    match ask.how {
        How::Settled { .. } => return end(core, state),
        How::Sent { .. } => return,
        How::Open | How::NotSent(_) | How::Signing => {}
    }
    let q = ask.of.clone();
    let sent = if not_now(state, &q, false).is_some() { None } else { state.answer(&q, None).ok() };
    let Some(ask) = asks(state) else { return };
    match sent {
        Some(n) => {
            (ask.n, ask.until) = (n, Some(Instant::now() + ANSWER));
            ask.how = How::Sent { yes: false };
            draw(core, state);
        }
        None => {
            ask.how = How::NotSent(words::line::TRY_AGAIN.into());
            anew(core, state);
        }
    }
}

// ---- what the computer says ----

/// A question came on line number `line` (`phone_ask`), asked for or not.
pub(crate) fn came(core: &Core, of: &str, line: u64, m: &Value) -> Option<Arc<Question>> {
    let q = Arc::new(Question::of(m, of, line)?);
    let mut state = core.line.held();
    state.asked.retain(|k| !(k.of == q.of && k.is(&q.session, &q.id)));
    state.asked.push(q.clone());
    let over = state.asked.len().saturating_sub(KEPT);
    state.asked.drain(..over);
    let Some(ask) = asks(&mut state).filter(|a| a.of.of == q.of && a.of.is(&q.session, &q.id)) else { return Some(q) };
    if matches!(ask.how, How::Settled { .. }) {
        return Some(q);
    }
    if ask.of.body == q.body && ask.of.words == q.words {
        // The same question on a line of its own: it can be answered there, and is asked under the same number.
        ask.of = q.clone();
        draw(core, &mut state);
    } else {
        // Never put in the place of the one that is read.
        settle_open(core, &mut state, words::line::CHANGED);
    }
    Some(q)
}

/// It is over, and stays until the person closes it: there is something for them to do.
fn settle_open(core: &Core, state: &mut State, text: &str) {
    if let Some(ask) = asks(state) {
        ask.how = How::Settled { taken: false, text: text.into() };
    }
    draw(core, state);
}

/// Whether the phone the computer names is this one.
fn is_ours(core: &Core, by: &str) -> bool {
    same_name(&core.setup.name, by)
}

/// Whether `by` is this phone's name as a computer keeps it: without the spaces round it, and maybe shorter (the
/// program keeps 60 characters of it, the last of them `…`). One that keeps it otherwise, such as with a hidden sign
/// written out, is not known by it: its yes then reads "allowed on ...", never "Taken".
fn same_name(name: &str, by: &str) -> bool {
    let (name, by) = (name.trim(), by.trim());
    !by.is_empty() && (by == name || (by.len() >= 50 && name.starts_with(by.trim_end_matches('…'))))
}

/// A question is settled there (`answered`), here or elsewhere.
pub(crate) fn answered(core: &Arc<Core>, of: &str, m: &Value) {
    let (Some(session), Some(id)) = (m["session"].as_str(), m["id"].as_str()) else { return };
    let mut state = core.line.held();
    state.asked.retain(|k| !(k.of == of && k.is(session, id)));
    let name = state.name_of(of);
    let Some(ask) = asks(&mut state).filter(|a| a.of.of == of && a.of.is(session, id)) else { return };
    let (answer, by) = (m["answer"].as_str().unwrap_or(""), m["by"].as_str().filter(|b| !b.is_empty()));
    match ask.how {
        How::Settled { .. } => {}
        How::Sent { yes: true } if answer == "yes" && by.is_some_and(|by| is_ours(core, by)) => {
            settle(core, &mut state, true, words::line::TAKEN.into());
        }
        // What the person wanted came about: there is nothing to read.
        How::Sent { yes: false } if answer == "no" => end(core, &mut state),
        _ => settle(core, &mut state, false, words::line::answered(answer, by, m["why"].as_str(), &name)),
    }
}

/// The computer did not take the answer (`phone_refused`). False: no sheet waits for it.
pub(crate) fn refused(core: &Arc<Core>, m: &Value, why: &LineError) -> bool {
    let mut state = core.line.held();
    let name = state.way().map(|u| u.of.clone()).map(|of| state.name_of(&of)).unwrap_or_default();
    let Some(ask) = asks(&mut state) else { return false };
    let is = match m["n"].as_u64() {
        Some(n) => ask.n == n,
        // An id is its session's own: `turn:7` is asked in many.
        None => m["id"] == ask.of.id.as_str() && m["session"] == ask.of.session.as_str(),
    };
    if !is || !matches!(ask.how, How::Sent { .. }) {
        return false;
    }
    ask.until = None;
    match why {
        LineError::Refused(why, _) if why == "gone" => {
            settle(core, &mut state, false, words::line::NOT_ASKED.into());
        }
        LineError::Refused(why, _) if why == "changed" => {
            // The one that is asked now is fetched, for when the person opens it.
            again(core, &ask.of.clone());
            settle_open(core, &mut state, words::line::CHANGED);
        }
        why => {
            ask.how = How::NotSent(words::line::refused_answer(why, &name));
            draw(core, &mut state);
        }
    }
    true
}

/// Asks the computer for the question once more: the same comes ([`came`]), another, or none.
fn again(core: &Arc<Core>, q: &Arc<Question>) {
    let (own, q) = (core.clone(), q.clone());
    core.run(async move {
        let asked = own.line.ask(json!({"type": "phone_question", "session": q.session, "id": q.id})).await;
        let mut state = own.line.held();
        let Some(ask) = asks(&mut state).filter(|a| a.of.of == q.of && a.of.is(&q.session, &q.id)) else { return };
        match asked {
            // It has the answer for long and still asks: it did not take it.
            Ok(_) if ask.until.is_none() && matches!(ask.how, How::Sent { .. }) => {
                ask.how = How::NotSent(words::line::TRY_AGAIN.into());
                draw(&own, &mut state);
            }
            Err(LineError::Refused(why, _)) if why == "gone" && !matches!(ask.how, How::Settled { .. }) => {
                settle(&own, &mut state, false, words::line::NOT_ASKED.into());
            }
            _ => {}
        }
    });
}

// ---- what happens to the line and the app ----

/// A line to computer `of` is up: the open question is asked for on it.
pub(crate) fn line_is_up(core: &Arc<Core>, of: &str) {
    let mut state = core.line.held();
    let q = asks(&mut state).filter(|a| a.of.of == of && !matches!(a.how, How::Settled { .. })).map(|a| a.of.clone());
    drop(state);
    if let Some(q) = q {
        again(core, &q);
    }
}

/// The line is no more, under its lock: what was on its way on it is not known to have come, and is not said again. A
/// fingerprint that is still asked for is asked for nothing any more: the sheet gets a new number.
pub(crate) fn line_is_gone(core: &Core, state: &mut State) {
    let Some(ask) = asks(state) else { return };
    let signing = ask.how == How::Signing;
    if signing || matches!(ask.how, How::Sent { .. }) {
        ask.how = How::NotSent(words::line::TRY_AGAIN.into());
        ask.until = None;
    }
    if signing {
        anew(core, state);
    } else {
        draw(core, state);
    }
}

/// Something of how things stand changed, under the lock: what the sheet says of it follows. A question of a computer
/// that is not the shown one any more has no sheet.
pub(crate) fn stands(core: &Core, state: &mut State) {
    let Some(of) = asks(state).map(|a| a.of.of.clone()) else { return };
    if state.is_shown(&of) {
        draw(core, state);
    } else {
        end(core, state);
    }
}

/// An answer that nobody took for long on a line that lives: the computer is asked whether it still waits.
pub(crate) fn late(core: &Arc<Core>) {
    let mut state = core.line.held();
    let Some(ask) = asks(&mut state) else { return };
    if ask.until.is_some_and(|until| Instant::now() >= until) {
        ask.until = None;
        let q = ask.of.clone();
        drop(state);
        again(core, &q);
    }
}

/// The app locked itself (`shell_locked`): no question stays open over it, and none is answered until it is opened
/// again.
pub(crate) fn lock(core: &Core, locked: bool) {
    let mut state = core.line.held();
    state.locked = locked;
    if locked {
        end(core, &mut state);
    }
}

/// Everything of a computer's questions goes, or of all.
pub(crate) fn forget(core: &Core, of: Option<&str>) {
    let mut state = core.line.held();
    state.asked.retain(|q| of.is_some_and(|of| of != q.of));
    if asks(&mut state).is_some_and(|a| of.is_none_or(|of| of == a.of.of)) {
        end(core, &mut state);
    }
}

/// The row a question belongs to, as the page has it.
pub(crate) fn row(q: &Question) -> String {
    list::row_of_session(&q.session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::shape;

    /// "Taken" is said for this phone's name alone: with or without the spaces round it, or cut as a computer keeps
    /// it (by bytes or by characters), and for no other.
    #[test]
    fn the_phone_the_computer_names_is_this_one_by_the_name_it_was_paired_with() {
        let long = "Sara's telephone for the shop, the one with the cracked glass, in the drawer by the till";
        let persian = "فروشگاه ".repeat(12);
        let kept: String = persian.chars().take(59).chain(['…']).collect();
        for (name, by) in [
            ("Pixel 8", "Pixel 8"),
            (" Pixel 8 ", " Pixel 8 "),
            (" Pixel 8 ", "Pixel 8"),
            (long, shape::cut(long, 64).as_str()),
            (long, &long[..50]),
            (persian.as_str(), kept.as_str()),
        ] {
            assert!(same_name(name, by), "{name:?} {by:?}");
        }
        for (name, by) in
            [("Pixel 8", "Pixel 80"), ("Pixel 8", "Pixel"), ("Pixel 8", ""), ("", ""), (" ", " "), (long, "Sara's")]
        {
            assert!(!same_name(name, by), "{name:?} {by:?}");
        }
    }
}
