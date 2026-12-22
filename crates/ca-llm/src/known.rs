//! What a gateway knows of its models beside what a request says: the window of each, and which of them, asked only as
//! a preference (a route's), lately did not answer. Every clone of the gateway shares it, so a sub-agent finds what the
//! session learned.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::ModelInfo;

/// How long a preferred model that did not answer is left out, so that each step of long work does not wait for it.
const REST: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Default)]
pub(crate) struct Known(Arc<RwLock<Facts>>);

#[derive(Debug, Default)]
struct Facts {
    /// The window and the longest answer of each model whose list says the window.
    listed: HashMap<String, (u64, Option<u64>)>,
    /// The window an engine said it holds as it refused a request.
    held: HashMap<String, u64>,
    resting: HashMap<String, Instant>,
}

impl Known {
    /// The models as the list last taken says them.
    pub fn list(&self, models: &[ModelInfo]) {
        if let Ok(mut f) = self.0.write() {
            f.listed = models
                .iter()
                .filter_map(|m| Some((m.id.clone(), (m.context.filter(|c| *c > 0)?, m.max_output))))
                .collect();
        }
    }

    /// An engine said how much it holds.
    pub fn holds(&self, model: &str, tokens: u64) {
        if tokens > 1000
            && let Ok(mut f) = self.0.write()
        {
            f.held.insert(model.to_string(), tokens);
        }
    }

    pub fn window_of(&self, model: &str) -> Option<(u64, Option<u64>)> {
        let f = self.0.read().ok()?;
        match (f.listed.get(model).copied(), f.held.get(model).copied()) {
            (Some((said, most)), held) => Some((held.map_or(said, |h| h.min(said)), most)),
            (None, held) => held.map(|h| (h, None)),
        }
    }

    pub fn rest(&self, model: &str) {
        if let Ok(mut f) = self.0.write() {
            f.resting.insert(model.to_string(), Instant::now());
        }
    }

    pub fn resting(&self, model: &str) -> bool {
        self.0.read().is_ok_and(|f| f.resting.get(model).is_some_and(|since| since.elapsed() < REST))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_the_lists_less_where_the_engine_holds_less() {
        let known = Known::default();
        assert_eq!(known.window_of("m"), None);
        let m = |id: &str, context| ModelInfo { id: id.into(), context, max_output: Some(900), ..Default::default() };
        known.list(&[m("m", Some(32_000)), m("unsaid", None)]);
        assert_eq!(known.window_of("m"), Some((32_000, Some(900))));
        assert_eq!(known.window_of("unsaid"), None);
        known.clone().holds("m", 16_384);
        known.holds("unsaid", 8_192);
        assert_eq!(known.window_of("m"), Some((16_384, Some(900))), "a clone shares what it learned");
        assert_eq!(known.window_of("unsaid"), Some((8_192, None)));
    }

    #[test]
    fn a_model_that_did_not_answer_rests() {
        let known = Known::default();
        assert!(!known.resting("m"));
        known.clone().rest("m");
        assert!(known.resting("m") && !known.resting("other"));
    }
}
