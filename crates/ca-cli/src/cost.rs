//! Money in the terminal, in `-p` and in the window: the person's prices (`models.prices`) given to a session's
//! meter, the limits `-p --max-cost` and `/goal --cost` begin with, and a cost in words. The counting and the limits
//! themselves are the gateway's (`ca_llm::money`).

use ca_agent::goal::Goal;
use ca_llm::money::{Money, Prices, Spent};
use ca_settings::{Settings, schema};

use crate::session::Prepared;

/// The prices in force, and what was not taken of them.
pub fn prices(settings: &Settings) -> (Prices, Vec<String>) {
    Prices::parse(&settings.value(&schema::PRICES))
}

/// An amount as the command line and `/goal` take it: more than nothing.
pub fn amount(text: &str, flag: &str) -> Result<Money, String> {
    Money::parse(text)
        .filter(|m| !m.is_zero())
        .ok_or_else(|| format!("{flag} takes an amount over zero in the currency of models.prices, like 0.50"))
}

/// The kinds of request a limited run makes with a model of their own (`agent.routes`): those the person would miss
/// if they went to another model without a word. A route's fallback, and a sub-agent's own model, come later or never:
/// with no price they are not used, and the person is told then.
const ROUTED: &[&str] = &["turn", "followup", "wrapup", "summary", "second-reading", "review", "subagent"];

/// Why a limit in money cannot be held as the session is set: a model it would use has no price, or is a provider's
/// app. None: it can.
pub fn refusal(p: &Prepared) -> Option<String> {
    let (gateway, model) = (&p.agent.gateway, &p.agent.model);
    let providers = gateway.providers().map(|p| p.name.as_str());
    if let Some(kind) = p.agent.apps.source(model, providers) {
        return Some(format!("There is no cost limit here: {}.", ca_agent::cost::app_refused(kind.product())));
    }
    unpriced(gateway, model, p.agent.policy.mode() == ca_agent::Mode::Plan)
}

/// The same for work that has no session (`code-arena review`): a model it would use has no price.
pub fn unpriced(gateway: &ca_llm::Gateway, model: &str, plans: bool) -> Option<String> {
    let plan = plans.then_some("plan");
    let routed = ROUTED.iter().copied().chain(plan).filter_map(|kind| {
        let model = gateway.router.get(kind)?.model.as_deref()?;
        Some((model, format!(" (the route of {kind} in agent.routes)")))
    });
    let mut missing: Vec<String> = Vec::new();
    for (model, whose) in std::iter::once((model, String::new())).chain(routed) {
        if !gateway.meter.has_price(model) && !missing.iter().any(|m| m.split(' ').next() == Some(model)) {
            missing.push(format!("{model}{whose}"));
        }
    }
    (!missing.is_empty()).then(|| {
        format!(
            "A cost limit needs the price of every model it would use, and models.prices has none for: {}. Give each \
             its input and output price per million tokens there (0 is a price).",
            missing.join(", ")
        )
    })
}

/// A goal the person set with a limit in money: its currency's label put on it, or why the limit cannot be held.
pub fn for_goal(goal: Goal, p: &Prepared) -> Result<Goal, String> {
    let mut goal = goal;
    // Its label goes with what it cost, limited or not.
    goal.budget.currency = p.agent.gateway.meter.has_prices().then(|| p.agent.gateway.meter.currency());
    match goal.cost_left().and_then(|_| refusal(p)) {
        Some(why) => Err(why),
        None => Ok(goal),
    }
}

/// A cost in words, marked where it is an estimate; none where it is not known.
pub fn words(spent: &Spent, currency: &str) -> Option<String> {
    let about = if spent.approx { "about " } else { "" };
    Some(format!("{about}{}", spent.known()?.words(currency)))
}

/// What `/cost` says of money after the tokens: what it came to, or why nothing says so. Nothing where the person
/// wrote no prices.
pub fn line(p: &Prepared) -> String {
    let meter = &p.agent.gateway.meter;
    let spent = meter.total();
    if !meter.has_prices() || spent == Spent::default() {
        return String::new();
    }
    match words(&spent, &meter.currency()) {
        Some(w) => format!(" Cost, with all that was asked beside it: {w}."),
        None => format!(
            " Cost: {} for the models with a price; none is known for {}.",
            spent.money.words(&meter.currency()),
            spent.unpriced.into_iter().collect::<Vec<_>>().join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_more_than_nothing() {
        assert_eq!(amount("0.5", "--cost").map(|m| m.to_string()), Ok("0.5".into()));
        for bad in ["0", "", "-1", "five", "$5", "0.00"] {
            assert!(amount(bad, "--cost").is_err_and(|e| e.starts_with("--cost takes an amount")), "{bad}");
        }
    }
}
