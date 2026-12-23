//! A turn under a limit in money (`-p --max-cost`, `/goal --cost`). The limit itself is the gateway's
//! ([`ca_llm::money::Meter`]), which every request of the session goes through; here is how a turn ends on it.

use crate::turn::{Events, TurnOutcome};

/// What a provider's app is told when it would be asked under a limit: what it costs is not known here.
pub fn app_refused(product: &str) -> String {
    format!(
        "{product} is billed by its own account and does not say what it costs, so it is not used while there is a cost limit"
    )
}

impl crate::Agent {
    /// The turn ends where its limit in money is reached, with what it did so far, and says so.
    pub(crate) fn ends_on_cost(&mut self, why: String, mut out: TurnOutcome, events: &mut dyn Events) -> TurnOutcome {
        events.notice(&format!("The turn ends here: {why}."));
        out.cost_limit = Some(why);
        out.refused = std::mem::take(&mut self.refused);
        out
    }
}
