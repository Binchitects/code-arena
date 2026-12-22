//! What the chat's pickers offer, in the driver's `state`: each model as the gateway describes it, the levels of
//! thinking, and the modes with what each lets run.
//!
//! - `model_info: [{id, context?, max_output?, tools, thinking, vision, levels?, default_thinking?}]`: one row for
//!   each of `models` the gateway described when the driver began (a model it did not describe has no row; `models`
//!   is still the list). `levels: [{level, label?}]` are the levels of thinking the model offers beside `default`
//!   (from its provider's report, Arena's presets, or its family; empty: none reaches it), `default_thinking` the
//!   level `default` sends it (Arena's default level).
//!   `vision_unsaid: true` with `vision: false`: nothing says whether it sees pictures, and it is sent them (a model of
//!   the person's own, or any where there is no Arena).
//! - `thinking_levels: [name]`: the levels for a model with no `levels` of its own, `default` (the model's own) and
//!   `off` first.
//! - `modes: [{name, description}]`: the four of `ca_agent::Mode`, in the order a picker shows them.

use std::sync::Mutex;

use ca_llm::ModelInfo;
use serde_json::{Value, json};

use crate::ide_ext::Shared;

/// The levels a face offers, as Arena's web chat sends them (`reasoning_effort`).
pub const THINKING_LEVELS: &[&str] = &["default", "off", "low", "medium", "high", "xhigh"];

/// The modes, each with what it lets run without asking. A safe Python run (run_code) is contained on Linux only:
/// there it runs unasked in auto-edit mode and runs in plan mode.
pub const MODES: &[(&str, &str)] = &[
    ("ask", "Edits and commands ask first"),
    (
        "auto-edit",
        if cfg!(target_os = "linux") {
            "File edits and safe Python run without asking; commands ask"
        } else {
            "File edits run without asking; commands ask"
        },
    ),
    (
        "plan",
        if cfg!(target_os = "linux") {
            "Read-only and safe Python; no edits, no commands"
        } else {
            "Read-only: no edits, no commands"
        },
    ),
    ("yolo", "Nothing asks: edits and commands run at once"),
];

/// The models as the gateway described them when the driver asked, kept for the driver's life.
#[derive(Default)]
pub struct Infos(Mutex<Vec<ModelInfo>>);

impl Infos {
    /// Keeps what the gateway said of its models (in place of what was kept).
    pub fn set(&self, all: Vec<ModelInfo>) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = all;
    }

    pub fn all(&self) -> Vec<ModelInfo> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// The gateway said the model sees pictures (one it did not describe does not).
    pub fn sees(&self, model: &str) -> bool {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|m| m.id == model && m.vision)
    }
}

/// One model's row, as a face reads it.
fn row(m: &ModelInfo) -> Value {
    let mut v = json!({"id": m.id, "tools": m.tools, "thinking": m.thinking, "vision": m.vision});
    if let Some(c) = m.context {
        v["context"] = json!(c);
    }
    if let Some(o) = m.max_output {
        v["max_output"] = json!(o);
    }
    if let Some(l) = &m.thinking_levels {
        v["levels"] = json!(l);
    }
    if let Some(d) = &m.default_thinking {
        v["default_thinking"] = json!(d);
    }
    v
}

/// The pickers' part of `state`.
pub fn state(sh: &Shared, v: &mut Value) {
    let infos = sh.kept.of::<Infos>().all();
    v["model_info"] = infos
        .iter()
        .filter(|m| sh.models.contains(&m.id))
        .map(|m| {
            let mut v = row(m);
            if m.vision_unsaid && (sh.arena.is_none() || sh.gateway.is_providers(&m.id)) {
                v["vision_unsaid"] = json!(true);
            }
            v
        })
        .collect();
    v["thinking_levels"] = json!(THINKING_LEVELS);
    v["modes"] = MODES.iter().map(|(name, description)| json!({"name": name, "description": description})).collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_row_says_only_what_the_gateway_said() {
        let full = ModelInfo {
            id: "m".into(),
            context: Some(131072),
            max_output: Some(16384),
            tools: true,
            thinking: false,
            vision: true,
            ..Default::default()
        };
        assert_eq!(
            row(&full),
            json!({"id": "m", "context": 131072, "max_output": 16384, "tools": true, "thinking": false, "vision": true})
        );
        let bare = ModelInfo { id: "n".into(), tools: true, thinking: true, ..Default::default() };
        assert_eq!(row(&bare), json!({"id": "n", "tools": true, "thinking": true, "vision": false}));
        let levels = vec![
            ca_llm::thinking::Level { level: "xhigh".into(), label: "Deep think".into() },
            ca_llm::thinking::Level::new("off"),
        ];
        let arena = ModelInfo { thinking_levels: Some(levels), default_thinking: Some("xhigh".into()), ..bare.clone() };
        assert_eq!(row(&arena)["levels"], json!([{"level": "xhigh", "label": "Deep think"}, {"level": "off"}]));
        assert_eq!(row(&arena)["default_thinking"], "xhigh");
        let none = ModelInfo { thinking_levels: Some(vec![]), ..bare };
        assert_eq!(row(&none)["levels"], json!([]), "none reaches it: said, so the face offers only default");
    }

    #[test]
    fn every_mode_the_session_takes_is_offered_once() {
        for (name, _) in MODES {
            assert_eq!(ca_agent::Mode::parse(name).map(|m| m.name()), Some(*name));
        }
        assert_eq!(MODES.len(), 4);
        // Where a safe run is contained (Linux), plan and auto-edit mode say it runs there; elsewhere it asks.
        for (name, description) in MODES {
            let said = description.contains("safe Python");
            assert_eq!(
                said,
                cfg!(target_os = "linux") && ["plan", "auto-edit"].contains(name),
                "{name}: {description}"
            );
        }
    }
}
