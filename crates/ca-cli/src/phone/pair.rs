//! Pairing: the code and its two minutes, the one phone that came with it, the six digits, the person's Allow with the
//! rights (`phone_allow`), and a phone not seen for 30 days, which is asked about the same way. The code's text, the
//! digits and the proof's bytes are `ca_phone::wire`'s.
//!
//! What is here is the state alone, with the time handed in: who says and hears it is `door`'s.
//!
//! - There is one code at a time, in memory alone, and it belongs to the dialog or terminal it was made for: it ends
//!   with that one.
//! - One phone comes with a code. A second one with the same secret, while the first waits, means that somebody else
//!   read it too: both are sent away and the code is over.
//! - A code is over once a phone that came with it goes, whether the person answered yes or no or the phone went by
//!   itself: closed there, its secret is one the person gave up, and nobody can tell that from a line that broke.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Instant;

use ca_phone::wire::limits::CODE_LIVES;
use ca_phone::wire::names::Right;
use tokio::sync::oneshot;

/// What becomes of a phone that is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It may come in: it is kept with its rights already.
    In,
    /// The word of `phone_refused`, and more words where it has some.
    No(&'static str, String),
}

/// Whom the person is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A new phone, with what is kept of it when it is let in.
    New { name: String, who: Vec<u8>, yes: Vec<u8>, digits: String },
    /// A paired one that was away for long, by its id, with what it may do.
    Away { id: String, name: String, seen: i64, right: Right },
}

/// A question to the person that is open.
#[derive(Debug)]
pub struct Want {
    pub asked: Asked,
    pub from: IpAddr,
    answer: oneshot::Sender<Answer>,
}

#[derive(Debug)]
struct Code {
    secret: [u8; 16],
    ends: Instant,
    /// The dialog or terminal it was made for.
    by: u64,
    /// The question about the phone that came with it.
    asked: Option<u64>,
}

/// What changed for those who listen on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// The code of `by` is over (`phone_code_end`).
    CodeOver { by: u64, why: &'static str },
    /// The question is not asked any more.
    WantOver(u64),
}

/// Why a phone that brought a secret goes no further: a word of `phone_refused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent(pub &'static str);

/// A question's number, and where its answer is heard.
pub type Open = (u64, oneshot::Receiver<Answer>);

#[derive(Debug, Default)]
pub struct Pairing {
    code: Option<Code>,
    wants: BTreeMap<u64, Want>,
    last: u64,
}

impl Pairing {
    /// A new code for `by`; the one before is over.
    pub fn code(&mut self, by: u64, secret: [u8; 16], now: Instant) -> Vec<Told> {
        let told = self.over("closed", "code_old");
        self.code = Some(Code { secret, ends: now + CODE_LIVES, by, asked: None });
        told
    }

    /// The dialog or terminal of the code is closed.
    pub fn closed(&mut self, by: u64) -> Vec<Told> {
        if self.code.as_ref().is_some_and(|c| c.by == by) { self.over("closed", "code_old") } else { Vec::new() }
    }

    /// Whether `secret` is the code's, for a phone that is about to be asked about. The code is not used up by it.
    pub fn holds(&self, secret: &[u8], now: Instant) -> Result<(), Sent> {
        match &self.code {
            // One that waits keeps its code alive, so that a second phone with it is seen.
            Some(c) if crate::instance::same(&c.secret, secret) && (c.asked.is_some() || now < c.ends) => Ok(()),
            _ => Err(Sent("code_old")),
        }
    }

    /// A phone with the code's secret and a good proof: the person is asked. A second one ends the code for both.
    pub fn came(&mut self, secret: &[u8], asked: Asked, from: IpAddr, now: Instant) -> (Result<Open, Sent>, Vec<Told>) {
        if let Err(e) = self.holds(secret, now) {
            return (Err(e), Vec::new());
        }
        if self.code.as_ref().is_some_and(|c| c.asked.is_some()) {
            return (Err(Sent("two_phones")), self.over("two_phones", "two_phones"));
        }
        let (number, answer) = self.ask(asked, from);
        if let Some(c) = &mut self.code {
            c.asked = Some(number);
        }
        (Ok((number, answer)), Vec::new())
    }

    /// The person is asked about a phone that needs no code.
    pub fn ask(&mut self, asked: Asked, from: IpAddr) -> Open {
        self.last += 1;
        let (answer, heard) = oneshot::channel();
        self.wants.insert(self.last, Want { asked, from, answer });
        (self.last, heard)
    }

    pub fn wants(&self) -> impl Iterator<Item = (u64, &Want)> {
        self.wants.iter().map(|(n, w)| (*n, w))
    }

    pub fn want(&self, number: u64) -> Option<&Want> {
        self.wants.get(&number)
    }

    /// The person's answer, which the phone is told. A yes is given only once the phone is kept.
    pub fn settle(&mut self, number: u64, answer: Answer) -> Vec<Told> {
        let Some(want) = self.wants.remove(&number) else { return Vec::new() };
        let _ = want.answer.send(answer);
        let mut told = vec![Told::WantOver(number)];
        if let Some(c) = self.code.take_if(|c| c.asked == Some(number)) {
            told.push(Told::CodeOver { by: c.by, why: "used" });
        }
        told
    }

    /// The phone went by itself, or waited too long (`late`): the code it came with is over.
    pub fn left(&mut self, number: u64, late: bool) -> Vec<Told> {
        if self.wants.remove(&number).is_none() {
            return Vec::new();
        }
        let mut told = vec![Told::WantOver(number)];
        if let Some(c) = self.code.take_if(|c| c.asked == Some(number)) {
            told.push(Told::CodeOver { by: c.by, why: if late { "old" } else { "used" } });
        }
        told
    }

    /// The code's end, when its time has come.
    pub fn tick(&mut self, now: Instant) -> Vec<Told> {
        if self.next().is_some_and(|ends| ends <= now) { self.over("old", "code_old") } else { Vec::new() }
    }

    /// When [`Pairing::tick`] has something to do; never while a phone waits (its own time ends that).
    pub fn next(&self) -> Option<Instant> {
        self.code.as_ref().filter(|c| c.asked.is_none()).map(|c| c.ends)
    }

    /// Everything ends: phones are switched off, or the computer has a new key.
    pub fn all_over(&mut self, no: &'static str) -> Vec<Told> {
        let mut told = self.over("closed", no);
        for (number, want) in std::mem::take(&mut self.wants) {
            let _ = want.answer.send(Answer::No(no, String::new()));
            told.push(Told::WantOver(number));
        }
        told
    }

    /// The code ends, and the phone that waits with it goes with `no`.
    fn over(&mut self, why: &'static str, no: &'static str) -> Vec<Told> {
        let Some(c) = self.code.take() else { return Vec::new() };
        let mut told = Vec::new();
        if let Some((number, want)) = c.asked.and_then(|n| Some((n, self.wants.remove(&n)?))) {
            let _ = want.answer.send(Answer::No(no, String::new()));
            told.push(Told::WantOver(number));
        }
        told.push(Told::CodeOver { by: c.by, why });
        told
    }
}

/// The right the person gave (`phone_allow.rights`); none of the three: not allowed.
pub fn given(rights: &serde_json::Value) -> Option<Right> {
    let names = rights.as_array()?.iter().filter_map(|r| r.as_str());
    Some(Right::of(names)).filter(|r| *r != Right::Nobody)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    const HOME: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    const SECRET: [u8; 16] = [7; 16];

    fn new(name: &str) -> Asked {
        Asked::New { name: name.into(), who: vec![], yes: vec![], digits: "123456".into() }
    }

    fn with_code(now: Instant) -> Pairing {
        let mut p = Pairing::default();
        assert_eq!(p.code(1, SECRET, now), []);
        p
    }

    fn over(by: u64, why: &'static str) -> Told {
        Told::CodeOver { by, why }
    }

    #[test]
    fn a_code_is_good_for_two_minutes_and_for_its_own_secret() {
        let now = Instant::now();
        let mut p = with_code(now);
        assert_eq!(p.holds(&[8; 16], now), Err(Sent("code_old")));
        assert_eq!(p.holds(&[], now), Err(Sent("code_old")));
        assert_eq!(p.holds(&SECRET, now + CODE_LIVES - Duration::from_millis(1)), Ok(()));
        assert_eq!(p.holds(&SECRET, now + CODE_LIVES), Err(Sent("code_old")));
        assert_eq!(p.tick(now), []);
        assert_eq!(p.tick(now + CODE_LIVES), [over(1, "old")]);
        assert_eq!(p.holds(&SECRET, now), Err(Sent("code_old")));
        assert_eq!(p.next(), None);
    }

    #[test]
    fn a_used_code_is_worth_nothing_after_a_yes_and_after_a_no() {
        for answer in [Answer::In, Answer::No("denied", String::new())] {
            let now = Instant::now();
            let mut p = with_code(now);
            let (number, mut heard) = p.came(&SECRET, new("a"), HOME, now).0.expect("asked");
            assert_eq!(p.settle(number, answer.clone()), [Told::WantOver(number), over(1, "used")]);
            assert_eq!(heard.try_recv(), Ok(answer));
            assert_eq!(p.came(&SECRET, new("a"), HOME, now).0.map(|_| ()), Err(Sent("code_old")));
            // Answered once: a second answer finds nothing.
            assert_eq!(p.settle(number, Answer::In), []);
        }
    }

    #[test]
    fn a_second_phone_with_the_same_code_sends_both_away_and_ends_it() {
        let now = Instant::now();
        let mut p = with_code(now);
        let (number, mut heard) = p.came(&SECRET, new("a"), HOME, now).0.expect("asked");
        // Even after the code's own time, while the first still waits.
        let (second, told) = p.came(&SECRET, new("b"), HOME, now + CODE_LIVES);
        assert_eq!(second.map(|_| ()), Err(Sent("two_phones")));
        assert_eq!(told, [Told::WantOver(number), over(1, "two_phones")]);
        assert_eq!(heard.try_recv(), Ok(Answer::No("two_phones", String::new())));
        assert_eq!(p.holds(&SECRET, now), Err(Sent("code_old")));
        assert_eq!(p.wants().count(), 0);
    }

    #[test]
    fn when_the_phone_goes_the_code_it_came_with_is_over() {
        let now = Instant::now();
        // Closed there or cut off, and with nobody's answer in time.
        for (late, why) in [(false, "used"), (true, "old")] {
            let mut p = with_code(now);
            let (number, _heard) = p.came(&SECRET, new("a"), HOME, now).0.expect("asked");
            assert_eq!(p.next(), None, "a phone waits: its own time counts");
            assert_eq!(p.left(number, late), [Told::WantOver(number), over(1, why)]);
            assert_eq!(p.left(number, late), []);
            assert_eq!(p.holds(&SECRET, now), Err(Sent("code_old")));
        }
        // A code made since then is another's, and one that nobody came with has nothing to do with a phone long away.
        let mut p = with_code(now);
        let away = Asked::Away { id: "a".into(), name: "a".into(), seen: 1, right: Right::Look };
        let (number, _heard) = p.ask(away, HOME);
        assert_eq!(p.left(number, false), [Told::WantOver(number)]);
        assert_eq!(p.holds(&SECRET, now), Ok(()));
    }

    #[test]
    fn a_code_ends_with_its_dialog_and_with_the_next_one() {
        let now = Instant::now();
        let mut p = with_code(now);
        assert_eq!(p.closed(2), [], "another's");
        let (number, mut heard) = p.came(&SECRET, new("a"), HOME, now).0.expect("asked");
        assert_eq!(p.closed(1), [Told::WantOver(number), over(1, "closed")]);
        assert_eq!(heard.try_recv(), Ok(Answer::No("code_old", String::new())));

        let mut p = with_code(now);
        assert_eq!(p.code(2, [9; 16], now), [over(1, "closed")]);
        assert_eq!(p.holds(&SECRET, now), Err(Sent("code_old")));
        assert_eq!(p.holds(&[9; 16], now), Ok(()));
    }

    #[test]
    fn a_phone_long_away_is_asked_about_with_no_code_and_switching_off_ends_every_question() {
        let now = Instant::now();
        let mut p = with_code(now);
        let away = Asked::Away { id: "a".into(), name: "a".into(), seen: 1, right: Right::Look };
        let (number, mut heard) = p.ask(away.clone(), HOME);
        assert_eq!(p.want(number).map(|w| &w.asked), Some(&away));
        // The code of another phone has nothing to do with it.
        let (second, mut other) = p.came(&SECRET, new("b"), HOME, now).0.expect("asked");
        assert_eq!(p.all_over("off"), [Told::WantOver(second), over(1, "closed"), Told::WantOver(number)]);
        assert_eq!(heard.try_recv(), Ok(Answer::No("off", String::new())));
        assert_eq!(other.try_recv(), Ok(Answer::No("off", String::new())));
    }

    #[test]
    fn no_rights_are_a_no_and_so_is_what_is_none() {
        assert_eq!(given(&json!(["look", "work"])), Some(Right::Work));
        assert_eq!(given(&json!(["look"])), Some(Right::Look));
        for no in [json!([]), json!(["root"]), json!(null), json!("work"), json!([1])] {
            assert_eq!(given(&no), None, "{no}");
        }
    }
}
