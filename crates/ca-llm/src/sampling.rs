//! A temperature and a seed asked of the model, for a run that has to be repeatable (benchmark mode). Nothing is
//! sent unless one is set: a request without them is exactly the request it always was.

use serde_json::{Value, json};

/// What to ask of the model besides the words: both optional.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub seed: Option<i64>,
}

impl Sampling {
    pub fn is_empty(&self) -> bool {
        self.temperature.is_none() && self.seed.is_none()
    }

    /// Puts them in a chat-completions body (Arena's gateway, or a provider of OpenAI's kind): both are standard fields.
    pub fn apply_openai(&self, body: &mut Value) {
        if let Some(t) = self.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(s) = self.seed {
            body["seed"] = json!(s);
        }
    }

    /// Puts them in a messages body (Anthropic's kind): it takes a temperature, and no seed (so none is sent). A
    /// request that thinks takes only its own temperature, so none is set on it.
    pub fn apply_anthropic(&self, body: &mut Value) {
        if let Some(t) = self.temperature
            && body.get("thinking").is_none()
        {
            body["temperature"] = json!(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_sampling_changes_nothing_and_a_set_one_adds_only_its_fields() {
        let base = json!({"model": "m", "messages": []});
        let mut b = base.clone();
        Sampling::default().apply_openai(&mut b);
        Sampling::default().apply_anthropic(&mut b);
        assert_eq!(b, base);
        assert!(Sampling::default().is_empty());
        let s = Sampling { temperature: Some(0.0), seed: Some(7) };
        s.apply_openai(&mut b);
        assert_eq!((b["temperature"].as_f64(), b["seed"].as_i64()), (Some(0.0), Some(7)));
        let mut a = base.clone();
        s.apply_anthropic(&mut a);
        assert_eq!(a["temperature"].as_f64(), Some(0.0));
        assert!(a.get("seed").is_none(), "Anthropic's messages take no seed");
        let mut thinking = json!({"model": "m", "thinking": {"type": "adaptive"}});
        s.apply_anthropic(&mut thinking);
        assert!(thinking.get("temperature").is_none());
    }
}
