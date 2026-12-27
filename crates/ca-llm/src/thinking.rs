//! The levels of thinking a model offers, and how a level reaches it.
//!
//! A model's levels come from the first that says them: its provider's own report (Anthropic's model list), Arena's
//! chat config (its presets, for the gateway's models that think), else a safe default for its family. "default" is
//! never among them: it is always offered, and sends nothing (on Arena's gateway, Arena's own default level when it
//! says one). A level is sent only where it reaches the model: one a provider would drop is not offered.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One level a model offers: its word on the wire, and how a menu names it (empty: the word).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Level {
    pub level: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl Level {
    pub fn new(level: &str) -> Level {
        Level { level: level.to_string(), label: String::new() }
    }
}

/// The words of a list of levels.
pub fn words(levels: &[Level]) -> Vec<String> {
    levels.iter().map(|l| l.level.clone()).collect()
}

fn of(words: &[&str]) -> Vec<Level> {
    words.iter().map(|w| Level::new(w)).collect()
}

/// The levels a model on Arena's gateway that thinks is offered when Arena's config does not say its presets: the
/// ones Code Arena has always offered.
pub const ARENA_FALLBACK: &[&str] = &["off", "low", "medium", "high", "xhigh"];

/// The levels from least to most, as their words sort: a level not here sorts with `medium`.
const ORDER: &[&str] = &["off", "none", "minimal", "low", "medium", "high", "xhigh", "max"];

fn rank(level: &str) -> usize {
    ORDER.iter().position(|l| *l == level).unwrap_or(4)
}

/// The most a model offers (never off): none when it offers no level.
pub fn top(levels: &[Level]) -> Option<String> {
    levels.iter().filter(|l| rank(&l.level) > 2).max_by_key(|l| rank(&l.level)).map(|l| l.level.clone())
}

/// A level as a model that offers `levels` takes it: itself when offered, else the nearest lower one it offers
/// (else its least). Off stays off. None when it offers no level (the level is not sent as chosen).
pub fn nearest(level: &str, levels: &[&str]) -> Option<String> {
    if levels.contains(&level) {
        return Some(level.to_string());
    }
    if level == "off" || level == "none" {
        return None;
    }
    let want = rank(level);
    let thinking: Vec<&&str> = levels.iter().filter(|l| rank(l) > 2).collect();
    thinking
        .iter()
        .filter(|l| rank(l) <= want)
        .max_by_key(|l| rank(l))
        .or_else(|| thinking.iter().min_by_key(|l| rank(l)))
        .map(|l| l.to_string())
}

/// How a chat template's refusal of a level begins.
pub(crate) const REFUSED: &str = "Unexpected reasoning effort";

/// The levels a model's chat template says it takes, where `said` is its refusal of the one sent ("Unexpected
/// reasoning effort medium. Supported efforts are xhigh, high, low and off."): empty where it names none, None where
/// it is another failure.
pub fn refused_effort(said: &str) -> Option<Vec<String>> {
    // The template's own source is quoted before the sentence itself: the last one is the sentence.
    let rest = &said[said.rfind(REFUSED)? + REFUSED.len()..];
    let Some((_, listed)) = rest.split_once("Supported efforts are ") else { return Some(vec![]) };
    let sentence = listed.split(['.', '\n']).next().unwrap_or_default();
    let words = sentence.split(|c: char| !c.is_ascii_alphanumeric());
    Some(words.filter(|w| ORDER.contains(w)).map(str::to_string).collect())
}

/// What Arena's chat config says of thinking: its presets (`{level, label}`), in its order, and its default level.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Arena {
    pub presets: Vec<Level>,
    pub default: Option<String>,
}

impl Arena {
    /// From `GET /api/code-arena/config`; none when it says no preset.
    pub fn from_config(c: &Value) -> Option<Arena> {
        let presets: Vec<Level> = c["presets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                let level = p["level"].as_str().filter(|l| !l.is_empty())?;
                Some(Level { level: level.to_string(), label: p["label"].as_str().unwrap_or("").to_string() })
            })
            .collect();
        if presets.is_empty() {
            return None;
        }
        let default = c["defaultThinking"].as_str().map(str::to_string);
        Some(Arena { presets, default })
    }

    /// The default level when it is one of the presets (else none: the model's own).
    pub fn default_level(&self) -> Option<&str> {
        self.default.as_deref().filter(|d| self.presets.iter().any(|p| p.level == *d))
    }
}

/// How an Anthropic model is asked to think, by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anthropic {
    /// `thinking: {type: enabled, budget_tokens}`: the models before 4.6 (and an id not known).
    Budget,
    /// `thinking: {type: adaptive}` and `output_config.effort`.
    Adaptive {
        /// It takes `xhigh` (4.7 and later).
        xhigh: bool,
        /// Leaving `thinking` out runs it without thinking (4.6 to 4.8); later ones think whatever is sent, and
        /// some refuse `disabled`, so Off is not offered there.
        off: bool,
        /// Its thinking is shown only when asked for (`display: summarized`, 4.7 and later).
        display: bool,
    },
}

/// The family of an Anthropic model id: `claude-opus-4-8`, `claude-sonnet-4-5-20250929`, `claude-fable-5-2`,
/// `claude-3-7-sonnet-latest`.
pub fn anthropic(model: &str) -> Anthropic {
    let m = model.to_ascii_lowercase();
    let m = m.rsplit('/').next().unwrap_or(&m);
    let Some(rest) = m.strip_prefix("claude-") else { return Anthropic::Budget };
    let parts: Vec<&str> = rest.split(['-', '.', '@']).collect();
    let family = parts.first().copied().unwrap_or("");
    if family == "fable" || family == "mythos" {
        return Anthropic::Adaptive { xhigh: true, off: false, display: true };
    }
    if !["opus", "sonnet", "haiku"].contains(&family) {
        return Anthropic::Budget;
    }
    let num = |i: usize| parts.get(i).and_then(|p| p.parse::<u32>().ok()).filter(|n| *n < 100);
    let Some(major) = num(1) else { return Anthropic::Budget };
    let minor = num(2).unwrap_or(0);
    match (major, minor) {
        (0..=3, _) | (4, 0..=5) => Anthropic::Budget,
        (4, 6) => Anthropic::Adaptive { xhigh: false, off: true, display: false },
        (4, _) => Anthropic::Adaptive { xhigh: true, off: true, display: true },
        _ => Anthropic::Adaptive { xhigh: true, off: false, display: true },
    }
}

/// The levels an Anthropic model offers, by its family.
pub fn anthropic_levels(model: &str) -> Vec<Level> {
    match anthropic(model) {
        Anthropic::Budget => of(&["off", "low", "medium", "high"]),
        Anthropic::Adaptive { xhigh, off, .. } => {
            let mut l = Vec::new();
            if off {
                l.push("off");
            }
            l.extend(["low", "medium", "high"]);
            if xhigh {
                l.push("xhigh");
            }
            l.push("max");
            of(&l)
        }
    }
}

/// The levels Anthropic's model list reports for a model (`capabilities.effort`), with Off where its family takes
/// it; none when it reports none, or the model is sent a budget (whose levels are not efforts: its family's).
pub fn anthropic_reported(model: &str, m: &Value) -> Option<Vec<Level>> {
    if anthropic(model) == Anthropic::Budget {
        return None;
    }
    let effort = m.get("capabilities")?.get("effort")?;
    if effort["supported"].as_bool() == Some(false) {
        return Some(Vec::new());
    }
    let said: Vec<&str> = ["low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|l| effort[*l]["supported"].as_bool() == Some(true))
        .collect();
    if said.is_empty() {
        return None;
    }
    let mut l = Vec::new();
    if anthropic_levels(model).iter().any(|l| l.level == "off") {
        l.push("off");
    }
    l.extend(said);
    Some(of(&l))
}

/// How a provider of OpenAI's kind is sent a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// Not at all: no level is offered (the model thinks as it does by itself).
    None,
    /// `reasoning_effort` (OpenAI's).
    Effort,
    /// `chat_template_kwargs` as Arena's gateway sends it (`reasoning_effort`, `enable_thinking: false`): a server of
    /// one's own that renders the model's template (vLLM, llama.cpp, SGLang).
    Kwargs,
}

impl Wire {
    /// As a provider's settings say it (`"thinking": "effort" | "kwargs" | "none"`).
    pub fn parse(word: &str) -> Option<Wire> {
        match word {
            "effort" => Some(Wire::Effort),
            "kwargs" => Some(Wire::Kwargs),
            "none" => Some(Wire::None),
            _ => None,
        }
    }

    /// The levels a model sent this way is offered.
    pub fn levels(self) -> Vec<Level> {
        match self {
            Wire::None => Vec::new(),
            Wire::Effort => of(&["low", "medium", "high"]),
            Wire::Kwargs => of(ARENA_FALLBACK),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_anthropic_models_family_is_read_from_its_id() {
        let adaptive = |xhigh, off, display| Anthropic::Adaptive { xhigh, off, display };
        assert_eq!(anthropic("claude-opus-4-7"), adaptive(true, true, true));
        assert_eq!(anthropic("claude-opus-4-8"), adaptive(true, true, true));
        assert_eq!(anthropic("claude-opus-4-6"), adaptive(false, true, false));
        assert_eq!(anthropic("claude-sonnet-4-6"), adaptive(false, true, false));
        assert_eq!(anthropic("claude-opus-5-5"), adaptive(true, false, true));
        assert_eq!(anthropic("claude-sonnet-5"), adaptive(true, false, true));
        assert_eq!(anthropic("claude-haiku-5-5"), adaptive(true, false, true));
        assert_eq!(anthropic("claude-fable-5-2"), adaptive(true, false, true));
        assert_eq!(anthropic("claude-haiku-4-5-20251001"), Anthropic::Budget);
        assert_eq!(anthropic("claude-sonnet-4-5"), Anthropic::Budget);
        assert_eq!(anthropic("claude-sonnet-4-20250514"), Anthropic::Budget, "a date is not a minor version");
        assert_eq!(anthropic("claude-3-7-sonnet-latest"), Anthropic::Budget);
        assert_eq!(anthropic("model-x"), Anthropic::Budget);
    }

    #[test]
    fn each_anthropic_family_offers_what_it_takes() {
        assert_eq!(words(&anthropic_levels("claude-opus-4-8")), ["off", "low", "medium", "high", "xhigh", "max"]);
        assert_eq!(words(&anthropic_levels("claude-opus-4-6")), ["off", "low", "medium", "high", "max"]);
        assert_eq!(words(&anthropic_levels("claude-opus-5-5")), ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(words(&anthropic_levels("claude-haiku-4-5")), ["off", "low", "medium", "high"]);
    }

    #[test]
    fn anthropics_report_wins_over_the_family() {
        let m = json!({"capabilities": {"effort": {"supported": true, "low": {"supported": true},
            "medium": {"supported": true}, "high": {"supported": true}, "xhigh": {"supported": false},
            "max": {"supported": true}}}});
        assert_eq!(
            words(&anthropic_reported("claude-opus-4-8", &m).expect("said")),
            ["off", "low", "medium", "high", "max"]
        );
        assert_eq!(anthropic_reported("claude-opus-4-8", &json!({"id": "x"})), None);
        let none = json!({"capabilities": {"effort": {"supported": false}}});
        assert_eq!(anthropic_reported("claude-opus-4-8", &none), Some(vec![]));
        // A model sent a budget takes no effort, yet thinks: its family's levels, not none.
        assert_eq!(anthropic_reported("claude-haiku-4-5", &none), None);
        assert!(!anthropic_levels("claude-haiku-4-5").is_empty());
    }

    #[test]
    fn a_templates_refusal_names_the_levels_it_takes() {
        let said = "\n------------\nWhile executing CallExpression at line 100, column 24 in source:\n...low', 'off') -%}\n    \
                    {{- raise_exception('Unexpected reasoning effort ' ~ reason...\n   ^\nError: Jinja Exception: \
                    Unexpected reasoning effort medium. Supported efforts are xhigh, high, low and off.";
        assert_eq!(refused_effort(said).expect("refused"), ["xhigh", "high", "low", "off"]);
        assert_eq!(refused_effort("Unexpected reasoning effort max").expect("refused"), [""; 0]);
        assert_eq!(refused_effort("Internal server error"), None);
    }

    #[test]
    fn a_level_a_model_lacks_falls_to_the_nearest_lower() {
        let l = ["off", "low", "medium", "high", "max"];
        assert_eq!(nearest("xhigh", &l).as_deref(), Some("high"));
        assert_eq!(nearest("max", &l).as_deref(), Some("max"));
        assert_eq!(nearest("minimal", &l).as_deref(), Some("low"), "below all: its least");
        assert_eq!(nearest("off", &["low", "high"]), None);
        assert_eq!(nearest("high", &[]), None);
        assert_eq!(top(&of(&l)).as_deref(), Some("max"));
        assert_eq!(top(&of(&["off"])), None);
        assert_eq!(top(&of(&["off", "low", "medium", "xhigh"])).as_deref(), Some("xhigh"));
    }

    #[test]
    fn arenas_config_gives_its_presets_and_its_default() {
        let c = json!({"presets": [{"level": "xhigh", "label": "Deep think"}, {"level": "medium", "label": "Balanced"},
            {"level": "off", "label": "No thinking"}], "defaultThinking": "medium"});
        let a = Arena::from_config(&c).expect("presets");
        assert_eq!(words(&a.presets), ["xhigh", "medium", "off"]);
        assert_eq!(a.presets[1].label, "Balanced");
        assert_eq!(a.default_level(), Some("medium"));
        let odd = json!({"presets": [{"level": "low"}], "defaultThinking": "high"});
        assert_eq!(Arena::from_config(&odd).expect("one").default_level(), None, "a default it does not offer");
        assert_eq!(Arena::from_config(&json!({"models": []})), None);
    }
}
