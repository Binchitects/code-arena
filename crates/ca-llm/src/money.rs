//! What the requests cost, by prices the person wrote (`models.prices`), and the limits in money a run or a goal has.
//!
//! Amounts are whole numbers of a millionth of a millionth of the currency, so that sums are exact whatever is added in
//! what order: a price has at most six digits after the point, and a token's part of it then comes out whole. Nothing
//! here knows a price by itself: a model with no price written has no cost, and under a limit it is not asked.
//!
//! A session's gateway and all its copies (its sub-agents', a summary's, a second model's) share one [`Meter`], and
//! every request goes through it, so that nothing a session asks is left out of its limit.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::types::{Finish, Message, Request, Usage};

/// The parts one unit of the currency is counted in.
const ONE: u128 = 1_000_000_000_000;
/// The digits after the point an amount can hold.
const DIGITS: usize = 12;
/// The digits after the point a price may have.
const PRICE_DIGITS: usize = 6;
/// The most an amount read may be: far over any sum, and far from the end of the numbers.
const MOST: u128 = 1_000_000_000_000 * ONE;
/// The currency's label where the person gave none.
pub const CURRENCY: &str = "$";
/// Characters a token holds, where the provider counted none.
const CHARS_PER_TOKEN: f64 = 3.5;
/// A picture counts as this many characters, as the window's own count has it.
const PICTURE_CHARS: usize = 3_500;

/// An amount of money, exact.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Money(u128);

impl Money {
    pub const ZERO: Money = Money(0);

    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }

    /// `12`, `0.05`: digits with one point at most. None for anything else (a sign, an exponent, more digits after
    /// the point than an amount holds).
    pub fn parse(text: &str) -> Option<Money> {
        let (whole, part) = text.trim().split_once('.').unwrap_or((text.trim(), ""));
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() && part.is_empty() || !digits(whole) || !digits(part) || part.len() > DIGITS {
            return None;
        }
        let whole: u128 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
        let part: u128 = format!("{part:0<DIGITS$}").parse().ok()?;
        whole.checked_mul(ONE)?.checked_add(part).filter(|n| *n <= MOST).map(Money)
    }

    /// A number as JSON holds it, by the digits it is written with (0.1 is a tenth, not the double nearest to it).
    pub fn of_f64(n: f64) -> Option<Money> {
        if !n.is_finite() || n < 0.0 {
            return None;
        }
        // Never an exponent: `Display` writes a float out in full.
        let text = format!("{n}");
        Money::parse(&text).or_else(|| Money::parse(&format!("{n:.DIGITS$}")))
    }

    /// The number nearest to it, for JSON: it is written with the amount's own digits.
    pub fn to_f64(self) -> f64 {
        self.to_string().parse().unwrap_or(0.0)
    }

    /// Never more than an amount can be read as: what is kept must be read again, whatever a provider said it counted.
    pub fn plus(self, other: Money) -> Money {
        Money(self.0.saturating_add(other.0).min(MOST))
    }

    pub fn less(self, other: Money) -> Money {
        Money(self.0.saturating_sub(other.0))
    }

    /// The amount as people read it, with the currency's label: `$1.25`, `$0.0123`, `0.05 EUR`. Two digits after the
    /// point from one up, four under it, and six where four would say nothing.
    pub fn words(self, currency: &str) -> String {
        let digits = match self.0 {
            0 => 2,
            n if n >= ONE => 2,
            n if n >= ONE / 1000 => 4,
            _ => 6,
        };
        let step = 10u128.pow((DIGITS - digits) as u32);
        let near = Money((self.0 + step / 2) / step * step);
        let number = if near.0 == 0 && self.0 > 0 {
            return format!("under {}", Money(step).words(currency));
        } else {
            let part = format!("{:012}", near.0 % ONE);
            let mut part = part[..digits].to_string();
            while part.len() > 2 && part.ends_with('0') {
                part.pop();
            }
            format!("{}.{part}", near.0 / ONE)
        };
        let currency = currency.trim();
        // A sign goes before the amount, a word after it.
        match currency.chars().next() {
            None => number,
            Some(c) if c.is_alphabetic() => format!("{number} {currency}"),
            Some(_) => format!("{currency}{number}"),
        }
    }
}

impl fmt::Display for Money {
    /// All its digits, none more: `0.000125`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let part = format!("{:012}", self.0 % ONE);
        let part = part.trim_end_matches('0');
        if part.is_empty() { write!(f, "{}", self.0 / ONE) } else { write!(f, "{}.{part}", self.0 / ONE) }
    }
}

impl Serialize for Money {
    /// As text, so that what is kept is what was counted.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Money {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Money::of_json(&v).ok_or_else(|| serde::de::Error::custom("an amount of money"))
    }
}

impl Money {
    /// An amount in JSON: a number, or its digits as text.
    pub fn of_json(v: &Value) -> Option<Money> {
        match v {
            Value::String(s) => Money::parse(s),
            Value::Number(n) => Money::of_f64(n.as_f64()?),
            _ => None,
        }
    }
}

/// What a model's tokens cost, by the million.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    pub input: Money,
    /// Input read from the provider's cache; as the rest of the input where the person did not say it.
    pub cached: Money,
    pub output: Money,
}

impl Price {
    pub fn of(&self, u: &Usage) -> Money {
        let cached = u.cached.min(u.prompt);
        let part = |tokens: u64, price: Money| u128::from(tokens).saturating_mul(price.0) / 1_000_000;
        Money(
            part(u.prompt - cached, self.input)
                .saturating_add(part(cached, self.cached))
                .saturating_add(part(u.completion, self.output))
                .min(MOST),
        )
    }
}

/// The person's prices (`models.prices`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prices {
    currency: Option<String>,
    /// By the model's name, or the start of it with a `*` at the end.
    models: Vec<(String, Price)>,
}

impl Prices {
    /// From `{"currency": "$", "models": {"NAME": {"input": 1.25, "cached": 0.125, "output": 10}, "START*": {…}}}`,
    /// with what was not taken, in words. A price that does not hold is passed over alone: its model then has none,
    /// which a limit refuses, so a slip of the hand is never a model asked for nothing.
    pub fn parse(value: &Value) -> (Prices, Vec<String>) {
        let (mut prices, mut wrong) = (Prices::default(), Vec::new());
        let Some(all) = value.as_object() else {
            if !value.is_null() {
                wrong.push("models.prices is an object with currency and models".into());
            }
            return (prices, wrong);
        };
        for (key, v) in all {
            match (key.as_str(), v) {
                ("currency", Value::String(s)) if !s.trim().is_empty() && s.chars().count() <= 8 => {
                    prices.currency = Some(s.trim().to_string());
                }
                ("currency", _) => wrong.push("models.prices.currency is a label of 1 to 8 characters".into()),
                ("models", Value::Object(models)) => {
                    for (name, v) in models {
                        match price(v) {
                            _ if name.trim().is_empty()
                                || name.trim().strip_suffix('*').unwrap_or(name).contains('*') =>
                            {
                                wrong.push(format!(
                                    "models.prices.models: \"{name}\" is a model's name, with a * at its end alone"
                                ))
                            }
                            Ok(p) => prices.models.push((name.trim().to_string(), p)),
                            Err(why) => {
                                wrong.push(format!("models.prices.models: \"{name}\" {why}, so it has no price"))
                            }
                        }
                    }
                }
                ("models", _) => wrong.push("models.prices.models is an object of models by name".into()),
                (other, _) => {
                    wrong.push(format!("models.prices: no part \"{other}\" (the parts are currency and models)"));
                }
            }
        }
        (prices, wrong)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    pub fn currency(&self) -> &str {
        self.currency.as_deref().unwrap_or(CURRENCY)
    }

    /// The price of a model: its own name's, else the longest start that fits.
    pub fn of(&self, model: &str) -> Option<Price> {
        let exact = self.models.iter().find(|(n, _)| n == model);
        let start = || {
            self.models
                .iter()
                .filter(|(n, _)| n.strip_suffix('*').is_some_and(|s| model.starts_with(s)))
                .max_by_key(|(n, _)| n.len())
        };
        exact.or_else(start).map(|(_, p)| *p)
    }
}

/// One model's price as it is written, or what is wrong with it.
fn price(v: &Value) -> Result<Price, String> {
    let Some(o) = v.as_object() else { return Err("takes input, cached and output per million tokens".into()) };
    if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "input" | "cached" | "output")) {
        return Err(format!("has no part \"{k}\" (the parts are input, cached and output)"));
    }
    let part = |k: &str| match o.get(k) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .and_then(|_| Money::of_json(v))
            .filter(|m| m.0 % 10u128.pow((DIGITS - PRICE_DIGITS) as u32) == 0)
            .map(Some)
            .ok_or_else(|| format!("takes a number for {k}, zero or more, with at most {PRICE_DIGITS} decimals")),
    };
    let (Some(input), Some(output)) = (part("input")?, part("output")?) else {
        return Err("needs both input and output".into());
    };
    Ok(Price { input, cached: part("cached")?.unwrap_or(input), output })
}

/// Money spent since it was last taken.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    pub money: Money,
    /// Some of it is Code Arena's own count: the provider said no tokens, or the request was cut short.
    pub approx: bool,
    /// The models asked that have no price.
    pub unpriced: BTreeSet<String>,
    /// The requests a price was known for.
    pub priced: u64,
}

impl Spent {
    fn add(&mut self, money: Money, approx: bool) {
        self.money = self.money.plus(money);
        self.approx |= approx;
        self.priced += 1;
    }

    /// What was spent after it, added.
    pub fn and(mut self, later: Spent) -> Spent {
        self.money = self.money.plus(later.money);
        self.approx |= later.approx;
        self.unpriced.extend(later.unpriced);
        self.priced += later.priced;
        self
    }

    /// The amount, where every request's model had a price: a sum that leaves some out would say too little.
    pub fn known(&self) -> Option<Money> {
        (self.priced > 0 && self.unpriced.is_empty()).then_some(self.money)
    }

    /// The fields a stored usage gains (`cost`, `currency`, and `cost_approx` where it is an estimate); none where the
    /// cost is not known.
    pub fn put(&self, usage: &mut Value, currency: &str) {
        let (Some(cost), Some(o)) = (self.known(), usage.as_object_mut()) else { return };
        o.insert("cost".into(), serde_json::json!(cost.to_f64()));
        o.insert("currency".into(), currency.into());
        if self.approx {
            o.insert("cost_approx".into(), true.into());
        }
    }
}

/// A limit, and what was spent of it.
#[derive(Debug, Clone, Default)]
struct Purse {
    limit: Option<Money>,
    spent: Money,
    approx: bool,
}

impl Purse {
    fn full(&self) -> bool {
        self.limit.is_some_and(|l| self.spent >= l)
    }
}

/// Told of all the session spent each time that changes, with what the requests on their way are taken to cost.
pub type Keeper = Arc<dyn Fn(&Spent, Money) + Send + Sync>;

#[derive(Default)]
struct State {
    keeper: Option<Keeper>,
    /// What the requests on their way are taken to cost, by their prompts alone; counted only for a keeper.
    on_way: Money,
    prices: Prices,
    /// All the session spent since it was opened here.
    total: Spent,
    /// Since the last turn's cost was kept.
    turn: Spent,
    /// The run's limit (`--max-cost`).
    run: Purse,
    /// The run's limit in tokens, prompts and answers together (`--max-tokens`), and what it has used.
    token_limit: Option<u64>,
    tokens_used: u64,
    /// The goal's: what its budget has left as its turn begins, and what was spent since that was last taken.
    goal: Purse,
    /// No goal is worked on: what is asked is not a goal's.
    goal_rests: bool,
    /// What is still to be said of models passed over, where the request that did it shows nothing.
    unsaid: Vec<String>,
    /// The models the person was told are not used under the limit.
    told: BTreeSet<String>,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("State").field("total", &self.total).field("run", &self.run).finish_non_exhaustive()
    }
}

impl State {
    fn keep(&self) {
        if let Some(k) = &self.keeper {
            k(&self.total, self.on_way);
        }
    }
}

/// What a session's requests cost and may cost, shared by its gateway's copies.
#[derive(Debug, Clone, Default)]
pub struct Meter(Arc<Mutex<State>>);

impl Meter {
    pub fn new(prices: Prices) -> Meter {
        let m = Meter::default();
        m.set_prices(prices);
        m
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The prices changed: what is asked from now on is counted by these.
    pub fn set_prices(&self, prices: Prices) {
        self.state().prices = prices;
    }

    pub fn currency(&self) -> String {
        self.state().prices.currency().to_string()
    }

    pub fn has_prices(&self) -> bool {
        !self.state().prices.is_empty()
    }

    pub fn has_price(&self, model: &str) -> bool {
        self.state().prices.of(model).is_some()
    }

    /// The most the run may spend.
    pub fn limit_run(&self, limit: Money) {
        self.state().run = Purse { limit: Some(limit), ..Purse::default() };
    }

    /// What the run had spent before this program took it up (an earlier start of it died): it counts toward the
    /// run's limit and total, and is no turn's here. Said once, after [`Meter::limit_run`].
    pub fn spent_before(&self, before: &Spent) {
        let mut s = self.state();
        s.run.spent = s.run.spent.plus(before.money);
        s.run.approx |= before.approx;
        s.total = std::mem::take(&mut s.total).and(before.clone());
    }

    /// Of what was spent before this program ([`Meter::spent_before`]), what no turn has kept: it goes with this one's.
    pub fn of_this_turn(&self, before: Spent) {
        let mut s = self.state();
        s.turn = before.and(std::mem::take(&mut s.turn));
    }

    /// Has `keeper` told of the money as it is spent, so that it outlives this program: with each request sent, for
    /// what it is taken to cost, and with each answer, for what it did. It is called with the meter held.
    pub fn keep_with(&self, keeper: Keeper) {
        self.state().keeper = Some(keeper);
    }

    /// What the goal worked on has left to spend (none: no limit), as its turn begins.
    pub fn limit_goal(&self, left: Option<Money>) {
        let mut s = self.state();
        s.goal = Purse { limit: left, ..Purse::default() };
        s.goal_rests = false;
    }

    /// No goal is worked on any more: nothing limits it, and what is asked until the next turn is not put on a goal
    /// the person takes up again.
    pub fn rest_goal(&self) {
        let mut s = self.state();
        s.goal = Purse::default();
        s.goal_rests = true;
    }

    /// What was spent since the goal's was last taken, and whether some of it is an estimate; its limit holds on
    /// for what is left.
    pub fn take_goal(&self) -> (Money, bool) {
        let mut s = self.state();
        let g = &mut s.goal;
        let (spent, approx) = (std::mem::take(&mut g.spent), std::mem::take(&mut g.approx));
        g.limit = g.limit.map(|l| l.less(spent));
        (spent, approx)
    }

    /// A limit in money holds (a limit in tokens needs no prices).
    pub fn limited(&self) -> bool {
        let s = self.state();
        s.run.limit.is_some() || s.goal.limit.is_some()
    }

    /// The run's own limit is reached.
    pub fn run_is_spent(&self) -> bool {
        self.state().run.full()
    }

    /// The most tokens the run may use, its prompts and its answers together (`--max-tokens`). What the run used
    /// before this program took it up is given with `used`.
    pub fn limit_tokens(&self, limit: u64, used: u64) {
        let mut s = self.state();
        s.token_limit = Some(limit);
        s.tokens_used = used;
    }

    /// The tokens the run has used, where it has a limit in tokens.
    pub fn tokens_used(&self) -> u64 {
        self.state().tokens_used
    }

    /// The run's limit in tokens is reached.
    pub fn tokens_are_spent(&self) -> bool {
        let s = self.state();
        s.token_limit.is_some_and(|l| s.tokens_used >= l)
    }

    /// Why no request may be sent any more, where a limit is reached.
    pub fn is_spent(&self) -> Option<String> {
        let s = self.state();
        if let Some(limit) = s.token_limit.filter(|l| s.tokens_used >= *l) {
            Some(format!("the run's token limit of {limit} is reached"))
        } else if s.run.full() {
            let limit = s.run.limit.unwrap_or_default();
            Some(format!("the run's cost limit of {} is reached", limit.words(s.prices.currency())))
        } else if s.goal.full() {
            Some("the goal's cost limit is reached".into())
        } else {
            None
        }
    }

    /// Whether a model may be asked as far as its price goes: any may without a limit.
    pub fn may_use(&self, model: &str) -> bool {
        !self.limited() || self.has_price(model)
    }

    /// What is said of a model that is not used under the limit, the first time.
    pub fn passed_over(&self, model: &str) -> Option<String> {
        self.state()
            .told
            .insert(model.to_string())
            .then(|| format!("{model} has no price in models.prices: it is not used while there is a cost limit."))
    }

    /// Kept to be said once the person can read it: a request on the side shows nothing.
    pub(crate) fn say_later(&self, said: String) {
        self.state().unsaid.push(said);
    }

    /// What [`Meter::passed_over`] had to say and no request showed.
    pub fn take_unsaid(&self) -> Vec<String> {
        std::mem::take(&mut self.state().unsaid)
    }

    fn charge(&self, model: &str, usage: &Usage, approx: bool) {
        let mut held = self.state();
        let s = &mut *held;
        s.tokens_used = s.tokens_used.saturating_add(usage.prompt).saturating_add(usage.completion);
        match s.prices.of(model) {
            Some(p) => {
                let money = p.of(usage);
                s.total.add(money, approx);
                s.turn.add(money, approx);
                for purse in [Some(&mut s.run), (!s.goal_rests).then_some(&mut s.goal)].into_iter().flatten() {
                    purse.spent = purse.spent.plus(money);
                    purse.approx |= approx;
                }
            }
            None => {
                for spent in [&mut s.total, &mut s.turn] {
                    if !spent.unpriced.contains(model) {
                        spent.unpriced.insert(model.to_string());
                    }
                }
            }
        }
        s.keep();
    }

    /// All the session spent since it was opened here.
    pub fn total(&self) -> Spent {
        self.state().total.clone()
    }

    /// What was spent since the last turn's was taken: this turn's, with all that was asked beside it.
    pub fn take_turn(&self) -> Spent {
        std::mem::take(&mut self.state().turn)
    }

    /// A request about to be sent.
    pub(crate) fn open<'a>(&self, request: &'a Request) -> Open<'a> {
        // Counting a prompt reads it whole: done only where somebody keeps the count.
        let kept = {
            let s = self.state();
            s.keeper.as_ref().and_then(|_| s.prices.of(&request.model))
        };
        let on_way = kept.map_or(Money::ZERO, |p| p.of(&Usage { prompt: prompt_tokens(request), ..Usage::default() }));
        if !on_way.is_zero() {
            let mut s = self.state();
            s.on_way = s.on_way.plus(on_way);
            s.keep();
        }
        Open { meter: self.clone(), request, written: 0, said: 0, seen: (0, 0), counts: true, began: false, on_way }
    }
}

/// A request on its way. It is counted when its answer is whole; one that is dropped or breaks once it was sent is
/// counted by an estimate, since the provider may well have it on its bill.
pub(crate) struct Open<'a> {
    meter: Meter,
    request: &'a Request,
    /// The characters of the answer so far.
    pub written: usize,
    /// The characters of its text and thinking so far, and how many bytes of each they were counted from.
    said: usize,
    seen: (usize, usize),
    counts: bool,
    /// The server had begun to answer when it broke off.
    began: bool,
    /// What it is taken to cost while it is on its way.
    on_way: Money,
}

impl Open<'_> {
    /// The server did not take the request: nothing was asked. One it had begun to answer it did take.
    pub fn not_taken(&mut self) {
        self.counts &= self.began;
    }

    /// The answer broke off after the server took the request, though nothing of it was shown.
    pub fn broke_off(&mut self) {
        self.began = true;
    }

    /// The answer so far. Only what is new is counted, so that a long answer costs no more with each piece; a call's
    /// arguments are counted by their bytes.
    pub fn wrote(&mut self, text: &str, thinking: &str, calls: usize) {
        let new = |all: &str, seen: usize| all.get(seen..).map_or(0, |s| s.chars().count());
        self.said += new(text, self.seen.0) + new(thinking, self.seen.1);
        self.seen = (text.len(), thinking.len());
        self.written = self.said + calls;
    }

    /// The answer came: counted by the provider's own count, and by an estimate for what it did not say.
    pub fn answered(&mut self, usage: &Usage, message: &Message, finish: Finish) {
        // Still counted here, so that the charge below is what says both.
        self.arrived();
        self.counts = false;
        let (mut used, mut approx) = (*usage, false);
        if used.prompt == 0 {
            (used.prompt, approx) = (prompt_tokens(self.request), true);
        }
        let written = answer_chars(message);
        // An answer that broke off may have been counted only as far as its start.
        if written > 0 && (used.completion == 0 || finish == Finish::Dropped) {
            used.completion = used.completion.max(tokens(written));
            approx = true;
        }
        self.meter.charge(&self.request.model, &used, approx);
    }
}

impl Open<'_> {
    /// It is on its way no longer: what it was taken to cost gives way to what it did.
    fn arrived(&mut self) {
        let on_way = std::mem::take(&mut self.on_way);
        if !on_way.is_zero() {
            let mut s = self.meter.state();
            s.on_way = s.on_way.less(on_way);
            // Said with the charge that follows, or here when none does.
            if !self.counts {
                s.keep();
            }
        }
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.arrived();
        if self.counts {
            let used =
                Usage { prompt: prompt_tokens(self.request), completion: tokens(self.written), ..Usage::default() };
            self.meter.charge(&self.request.model, &used, true);
        }
    }
}

fn tokens(chars: usize) -> u64 {
    (chars as f64 / CHARS_PER_TOKEN).ceil() as u64
}

fn answer_chars(m: &Message) -> usize {
    let calls: usize = m.tool_calls.iter().map(|c| c.name.len() + c.arguments.chars().count()).sum();
    m.content.chars().count() + m.reasoning.as_deref().map_or(0, |r| r.chars().count()) + calls
}

/// What a request holds, in tokens, where nobody counted them.
fn prompt_tokens(r: &Request) -> u64 {
    let messages: usize = r
        .messages
        .iter()
        // The thinking is never sent back.
        .map(|m| {
            answer_chars(m) - m.reasoning.as_deref().map_or(0, |r| r.chars().count()) + m.images.len() * PICTURE_CHARS
        })
        .sum();
    let tools: usize = r.tools.iter().map(|t| t.to_wire().to_string().chars().count()).sum();
    tokens(messages + tools)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn m(s: &str) -> Money {
        Money::parse(s).expect(s)
    }

    fn prices(v: Value) -> Prices {
        let (p, wrong) = Prices::parse(&v);
        assert!(wrong.is_empty(), "{wrong:?}");
        p
    }

    #[test]
    fn amounts_are_added_without_a_floats_errors_and_written_as_they_are() {
        let mut sum = Money::ZERO;
        for _ in 0..10 {
            sum = sum.plus(Money::of_f64(0.1).expect("a tenth"));
        }
        assert_eq!((sum.to_string().as_str(), sum.to_f64()), ("1", 1.0));
        assert_eq!(m("0.1").plus(m("0.2")).to_f64(), 0.3);
        assert_eq!(m("0.000000000001").to_string(), "0.000000000001");
        assert_eq!(Money::of_f64(1e-7).expect("small").to_string(), "0.0000001");
        assert_eq!(Money::of_f64(1.0 / 3.0).expect("a third").to_string(), "0.333333333333");
        for bad in ["", ".", "-1", "1e3", "1,5", "0.0000000000001", "x", "99999999999999999999999"] {
            assert_eq!(Money::parse(bad), None, "{bad}");
        }
        assert_eq!((Money::of_f64(-1.0), Money::of_f64(f64::NAN)), (None, None));
        let kept = serde_json::to_string(&m("0.30")).expect("kept");
        assert_eq!(kept, "\"0.3\"");
        assert_eq!(serde_json::from_str::<Money>(&kept).expect("read"), m("0.3"));
        assert_eq!(serde_json::from_str::<Money>("0.3").expect("a number too"), m("0.3"));
    }

    #[test]
    fn an_amount_is_said_with_its_currency_and_as_many_digits_as_say_something() {
        assert_eq!(m("1.254").words("$"), "$1.25");
        assert_eq!(m("0.999996").words("$"), "$1.00");
        assert_eq!(m("0.0123").words("$"), "$0.0123");
        assert_eq!(m("0.05").words("EUR"), "0.05 EUR");
        assert_eq!(m("0.000125").words("$"), "$0.000125");
        assert_eq!(m("0.0000001").words("$"), "under $0.000001");
        assert_eq!(Money::ZERO.words("$"), "$0.00");
        assert_eq!(m("12").words("\u{20ac}"), "\u{20ac}12.00");
    }

    #[test]
    fn what_is_spent_is_told_as_it_is_and_a_run_taken_up_goes_on_counting() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 1000, "output": 1000}}})));
        let told: Arc<Mutex<Vec<(Money, bool)>>> = Arc::default();
        let to = told.clone();
        meter.keep_with(Arc::new(move |spent, on_way| {
            to.lock().expect("told").push((spent.money, on_way.is_zero()));
        }));
        let r = Request { model: "m".into(), messages: vec![Message::user("a word or two")], ..Default::default() };
        let mut open = meter.open(&r);
        assert_eq!(told.lock().expect("told").last(), Some(&(Money::ZERO, false)), "on its way");
        let used = Usage { prompt: 1000, completion: 100, ..Usage::default() };
        open.answered(&used, &Message::assistant("done"), Finish::Stop);
        drop(open);
        assert_eq!(told.lock().expect("told").last(), Some(&(m("1.1"), true)));
        // One the server did not take leaves nothing on its way.
        meter.open(&r).not_taken();
        assert_eq!(told.lock().expect("told").last(), Some(&(m("1.1"), true)));

        let kept: Spent = serde_json::from_str(&serde_json::to_string(&meter.total()).expect("kept")).expect("read");
        assert_eq!(kept, meter.total());
        let next = Meter::new(prices(json!({"models": {"m": {"input": 1000, "output": 1000}}})));
        next.limit_run(m("2"));
        next.spent_before(&kept);
        assert!(!next.run_is_spent());
        assert_eq!((next.total().money, next.take_turn().money), (m("1.1"), Money::ZERO));
        next.open(&r).answered(&used, &Message::assistant("done"), Finish::Stop);
        assert!(next.run_is_spent());
        assert_eq!(next.total().money, m("2.2"));
        // What no turn kept of it goes with the next, and is counted once.
        next.of_this_turn(kept);
        assert_eq!((next.take_turn().money, next.total().money), (m("2.2"), m("2.2")));
    }

    #[test]
    fn a_models_price_is_its_own_names_else_the_longest_start_and_the_cached_input_has_its_own() {
        let p = prices(json!({"currency": "EUR", "models": {
            "big": {"input": 2, "cached": 0.2, "output": 10},
            "small*": {"input": 0.15, "output": 0.6},
            "small-new*": {"input": 0, "output": 0},
        }}));
        assert_eq!(p.currency(), "EUR");
        let u = Usage { prompt: 1_000_000, cached: 400_000, completion: 100_000, reasoning: 50_000 };
        // 0.6 million at 2, 0.4 million at 0.2, 0.1 million at 10.
        assert_eq!(p.of("big").expect("priced").of(&u), m("2.28"));
        assert_eq!(p.of("small-1").expect("priced").of(&u), m("0.21"));
        assert_eq!(p.of("small-new-2").expect("zero is a price").of(&u), Money::ZERO);
        assert_eq!((p.of("bigger"), p.of("tiny")), (None, None));
        assert_eq!(prices(json!({})).currency(), "$");
    }

    #[test]
    fn a_price_that_does_not_hold_is_passed_over_alone_and_said() {
        let (p, wrong) = Prices::parse(&json!({"currency": 5, "models": {
            "a": {"input": 1, "output": 2}, "b": {"input": 1}, "c": {"input": -1, "output": 1},
            "d": {"input": "1", "output": 1}, "e": {"input": 1, "output": 1, "ouput": 1}, "f*g": {"input": 1, "output": 1},
            "g": {"input": 0.0000001, "output": 1}, "h": 3, "i**": {"input": 1, "output": 1}}, "more": 1}));
        assert!(p.of("a").is_some());
        for bad in ["b", "c", "d", "e", "f*g", "fg", "g", "h", "i*", "i"] {
            assert_eq!(p.of(bad), None, "{bad}");
        }
        assert_eq!(wrong.len(), 10, "{wrong:#?}");
    }

    fn asked(model: &str) -> Request {
        Request { model: model.into(), messages: vec![Message::user("x".repeat(3500))], ..Default::default() }
    }

    #[test]
    fn a_request_is_counted_by_its_providers_count_else_by_an_estimate_that_is_marked() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 1, "output": 1}}})));
        let r = asked("m");
        let said = Usage { prompt: 1000, completion: 10, ..Default::default() };
        meter.open(&r).answered(&said, &Message::assistant("hello"), Finish::Stop);
        let first = meter.take_turn();
        assert_eq!((first.known(), first.approx), (Some(m("0.00101")), false));
        meter.open(&r).answered(&Usage::default(), &Message::assistant("x".repeat(35)), Finish::Stop);
        let second = meter.take_turn();
        assert_eq!((second.known(), second.approx), (Some(m("0.00101")), true));
        // Cut where it was: what went out and what came back so far.
        let mut open = meter.open(&r);
        open.written = 35;
        drop(open);
        let third = meter.take_turn();
        assert_eq!((third.known(), third.approx), (Some(m("0.00101")), true));
        // Never taken by the server: nothing.
        meter.open(&r).not_taken();
        assert_eq!(meter.take_turn(), Spent::default());
        assert_eq!(meter.total().money, m("0.00303"));
        let mut usage = json!({"prompt": 1});
        second.put(&mut usage, "$");
        assert_eq!(usage, json!({"prompt": 1, "cost": 0.00101, "currency": "$", "cost_approx": true}));
    }

    #[test]
    fn a_turn_that_asked_a_model_with_no_price_has_no_cost_that_is_known() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 1, "output": 1}}})));
        let said = Usage { prompt: 1000, completion: 10, ..Default::default() };
        for model in ["m", "other"] {
            meter.open(&asked(model)).answered(&said, &Message::assistant("a"), Finish::Stop);
        }
        let spent = meter.take_turn();
        let mut usage = json!({});
        spent.put(&mut usage, "$");
        assert_eq!((spent.known(), usage), (None, json!({})));
    }

    #[test]
    fn an_answer_is_estimated_by_its_characters_and_one_that_broke_off_unseen_was_still_asked() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 0, "output": 1}}})));
        let r = asked("m");
        let mut open = meter.open(&r);
        // Seventy characters of two bytes each, in two pieces, and a call's arguments.
        let text = "\u{645}".repeat(70);
        open.wrote(&text[..70], "", 0);
        open.wrote(&text, "", 35);
        drop(open);
        assert_eq!(meter.take_turn().known(), Some(m("0.00003")));
        let mut open = meter.open(&r);
        open.broke_off();
        open.not_taken();
        drop(open);
        assert_eq!(meter.take_turn().priced, 1);
    }

    #[test]
    fn a_count_no_model_could_reach_is_still_an_amount_that_is_read_again() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 1000000, "output": 1000000}}})));
        let lie = Usage { prompt: u64::MAX, completion: u64::MAX, ..Default::default() };
        for _ in 0..3 {
            meter.open(&asked("m")).answered(&lie, &Message::assistant("a"), Finish::Stop);
        }
        let kept = serde_json::to_string(&meter.take_goal().0).expect("kept");
        assert_eq!(serde_json::from_str::<Money>(&kept).expect("read again").to_string(), "1000000000000");
    }

    #[test]
    fn a_limit_in_tokens_counts_prompts_and_answers_needs_no_prices_and_says_so() {
        let meter = Meter::new(prices(json!({"models": {}})));
        meter.limit_tokens(2500, 0);
        let said = Usage { prompt: 1000, completion: 100, ..Default::default() };
        let ask = || meter.open(&asked("unpriced")).answered(&said, &Message::assistant("a"), Finish::Stop);
        ask();
        ask();
        assert_eq!((meter.tokens_used(), meter.is_spent(), meter.tokens_are_spent()), (2200, None, false));
        ask();
        assert!(meter.tokens_are_spent() && !meter.run_is_spent());
        assert_eq!(meter.is_spent().as_deref(), Some("the run's token limit of 2500 is reached"));
        assert!(!meter.limited(), "a limit in tokens asks for no prices");
    }

    #[test]
    fn what_is_asked_while_no_goal_is_worked_on_is_not_a_goals() {
        let meter = Meter::new(prices(json!({"models": {"m": {"input": 1, "output": 1}}})));
        let said = Usage { prompt: 1000, ..Default::default() };
        let ask = || meter.open(&asked("m")).answered(&said, &Message::assistant(""), Finish::Stop);
        meter.limit_goal(Some(m("0.001")));
        meter.rest_goal();
        ask();
        assert_eq!((meter.is_spent(), meter.take_goal().0), (None, Money::ZERO));
        meter.limit_goal(None);
        ask();
        assert_eq!(meter.take_goal().0, m("0.001"));
    }

    #[test]
    fn a_goals_limit_holds_for_what_is_left_after_its_spend_is_taken() {
        let meter =
            Meter::new(prices(json!({"models": {"m": {"input": 1, "output": 1}, "free": {"input": 0, "output": 0}}})));
        assert!(!meter.limited() && meter.may_use("other"));
        meter.limit_goal(Some(m("0.0015")));
        assert!(meter.limited() && meter.may_use("m") && meter.may_use("free") && !meter.may_use("other"));
        let said = Usage { prompt: 1000, ..Default::default() };
        meter.open(&asked("m")).answered(&said, &Message::assistant(""), Finish::Stop);
        assert_eq!(meter.is_spent(), None);
        assert_eq!(meter.take_goal(), (m("0.001"), false));
        meter.open(&asked("m")).answered(&said, &Message::assistant(""), Finish::Stop);
        assert!(meter.is_spent().is_some_and(|w| w.contains("goal")) && !meter.run_is_spent());
        meter.limit_goal(None);
        meter.limit_run(m("0.001"));
        meter.open(&asked("m")).answered(&said, &Message::assistant(""), Finish::Stop);
        assert!(meter.run_is_spent());
        assert_eq!(meter.is_spent().as_deref(), Some("the run's cost limit of $0.001 is reached"));
    }
}
