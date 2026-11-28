//! Run Without Debugging (Ctrl+F5): a launch configuration run as a plain program, in a terminal tab of its own
//! titled with its name, after its preLaunchTask and before its postDebugTask (`ide_dap::run` in the driver).
//!
//! How a run is asked for:
//!
//! 1. The command lists the configurations (`run_configs{asked: "run_without_debugging"}`): as VS Code does,
//!    the one chosen for F5 (else launch.json's first) is run at once; with none in launch.json, a single detected
//!    one is run and several are offered in a pick ("Select a launch configuration"), the last one run lit first.
//! 2. `run_start{name, context}` ([`start`], which the Run and Debug view also calls): `context` is the editor's
//!    file, line and selection, as for a task.
//! 3. The session may answer `run_needs{name, inputs}` (asked as a task's are, then sent again with the answers),
//!    `run_untrusted{name, commands}` (Restricted Mode: the person says whether they may run) or
//!    `run_failed{name, error}` (said in a toast). `run_started{replaces}` puts the new run's tab where the last
//!    run's was.
//!
//! What every part has (`register`, `take`) is said in `ext.rs`.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate};
use serde_json::{Value, json};

use crate::commands::{add, command};
use crate::menus::{Menu, item};
use crate::state::{Send, Ui};
use crate::widgets::dialog::{self, Kind};
use crate::widgets::{quick, toast};

pub const RUN: &str = "workbench.action.debug.run";

/// What the run's list is asked for with.
const ASKED: &str = "run_without_debugging";

/// This part's state in a window.
#[derive(Clone, Copy)]
struct Runs {
    /// The last `run_start` sent, whose context and inputs an answer that asks for more is sent again with.
    asked: RwSignal<Value>,
}

impl crate::ext::State for Runs {
    fn new(ui: Ui) -> Self {
        Runs { asked: ui.scope.create_rw_signal(Value::Null) }
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    add(command(RUN, "Debug", "Run Without Debugging", |_, send| send(json!({"type": "run_configs", "asked": ASKED})))
        .keys("Ctrl+F5"));
    crate::menus::add(
        Menu::TitleBar(crate::menus::RUN),
        item(RUN).title("Run Without Debugging").group("1_debug").order(2),
    );
}

/// Runs the configuration `name` without its debugger, with the editor as it is now.
pub fn start(ui: Ui, send: &Send, name: &str) {
    let m = json!({"type": "run_start", "name": name, "context": crate::tasks_run::context(ui)});
    ui.state::<Runs>().asked.set(m.clone());
    send(m);
}

/// The last run asked for, sent again with `more` laid over it (its inputs, `allow`).
fn again(ui: Ui, send: &Send, name: &str, more: Value) {
    let mut m = ui.state::<Runs>().asked.get_untracked();
    if m["name"] != name {
        m = json!({"type": "run_start", "name": name, "context": crate::tasks_run::context(ui)});
    }
    for (k, v) in more.as_object().into_iter().flatten() {
        m[k.as_str()] = v.clone();
    }
    ui.state::<Runs>().asked.set(m.clone());
    send(m);
}

/// The configurations a pick offers: launch.json's then the detected ones, the hidden left out.
fn rows(m: &Value) -> Vec<quick::Item> {
    m["configurations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["hidden"] != true)
        .map(|c| {
            let name = c["name"].as_str().unwrap_or("");
            let detected = c["source"] == "detected";
            quick::item(name, name)
                .description(c["program"].as_str().unwrap_or(""))
                .icon(if detected { "lightbulb" } else { "debug-alt" })
                .group(if detected { "detected" } else { "launch.json" })
        })
        .collect()
}

/// The configuration Ctrl+F5 runs without a pick, as VS Code's does: the one chosen for F5 (`selected`) when it is
/// still listed and not a compound, else launch.json's first shown. None when launch.json has none: the detected ones
/// are picked from.
pub fn chosen(m: &Value, selected: Option<&str>) -> Option<String> {
    let shown: Vec<&Value> =
        m["configurations"].as_array().into_iter().flatten().filter(|c| c["hidden"] != true).collect();
    let named = |name: &str| shown.iter().any(|c| c["name"] == name);
    if let Some(name) = selected.filter(|n| named(n)) {
        return Some(name.to_string());
    }
    shown.iter().find(|c| c["source"] != "detected").and_then(|c| c["name"].as_str()).map(String::from)
}

/// The session's list, taken when it was asked for a run.
fn listed(ui: Ui, send: &Send, m: &Value) {
    let errors: Vec<&str> = m["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !errors.is_empty() {
        toast::warning(ui, &errors.iter().take(3).copied().collect::<Vec<_>>().join(" "));
    }
    let selected = crate::debug::session::state(ui).selected.get_untracked();
    if let Some(name) = chosen(m, selected.as_deref()) {
        start(ui, send, &name);
        return;
    }
    let items = rows(m);
    let send = send.clone();
    match items.as_slice() {
        [] => {
            toast::info(ui, "No launch configuration found. Add one to .vscode/launch.json.");
        }
        [one] => start(ui, &send, &one.id),
        _ => {
            let last = ui.state::<Runs>().asked.get_untracked()["name"].as_str().unwrap_or("").to_string();
            quick::pick("Run Without Debugging")
                .placeholder("Select a launch configuration")
                .items(items)
                .active(&last)
                .open(ui, move |picked| {
                    if let Some(item) = picked {
                        start(ui, &send, &item.id);
                    }
                });
        }
    }
}

/// Restricted Mode: the commands the run would start are shown, and the person says whether they may run.
fn untrusted(ui: Ui, send: &Send, m: &Value) {
    let name = m["name"].as_str().unwrap_or("").to_string();
    let commands: Vec<&str> = m["commands"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let detail = format!(
        "This folder is in Restricted Mode: its programs run only once you trust it. Running '{name}' runs:\n\n{}",
        commands.iter().map(|c| format!("  {c}")).collect::<Vec<_>>().join("\n")
    );
    let send = send.clone();
    dialog::ask(&format!("Run '{name}' of a folder you do not trust?"))
        .kind(Kind::Warning)
        .detail(&detail)
        .button("Trust Folder and Run")
        .button("Run Once")
        .open(ui, move |a| match a.button {
            Some(0) => {
                send(json!({"type": "trust_set", "trusted": true}));
                again(ui, &send, &name, json!({"allow": true}));
            }
            Some(1) => again(ui, &send, &name, json!({"allow": true})),
            _ => {}
        });
}

/// The session's messages that are this part's, taken in; none is taken away from the rest.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let name = m["name"].as_str().unwrap_or("");
    match m["type"].as_str().unwrap_or("") {
        "run_configs" if m["asked"] == ASKED => listed(ui, send, m),
        "run_needs" => {
            let (send, name) = (send.clone(), name.to_string());
            let inputs = m["inputs"].as_array().cloned().unwrap_or_default();
            let had = ui.state::<Runs>().asked.get_untracked()["inputs"].clone();
            crate::tasks_run::ask_inputs(ui, &inputs, move |answers| {
                let Some(mut answers) = answers else { return };
                for (k, v) in had.as_object().into_iter().flatten() {
                    answers.entry(k.clone()).or_insert(v.clone());
                }
                again(ui, &send, &name, json!({"inputs": answers}));
            });
        }
        "run_untrusted" => untrusted(ui, send, m),
        "run_failed" | "run_stop" => {
            if let Some(error) = m["error"].as_str() {
                toast::error_of(error).source("Run").show_in(ui);
            }
            if let Some(id) = m["terminal"].as_u64().filter(|_| m["type"] == "run_failed") {
                crate::terminal::show_tab(ui, id);
            }
        }
        "run_started" => {
            if let (Some(old), Some(new)) = (m["replaces"].as_u64(), m["terminal"].as_u64()) {
                crate::terminal::reuse(ui, send, old, new);
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pick_offers_launch_json_then_the_detected_without_the_hidden() {
        let m = json!({"configurations": [
            {"name": "App", "source": "launch", "program": "/w/app"},
            {"name": "Secret", "source": "launch", "hidden": true},
            {"name": "Rust: x", "source": "detected", "program": "target/debug/x"},
        ]});
        let items = rows(&m);
        let seen: Vec<(&str, &str)> = items.iter().map(|i| (i.id.as_str(), i.group.as_str())).collect();
        assert_eq!(seen, [("App", "launch.json"), ("Rust: x", "detected")]);
    }

    #[test]
    fn ctrl_f5_runs_the_chosen_configuration_else_launch_json_first_else_asks() {
        let m = json!({"configurations": [
            {"name": "Secret", "source": "launch", "hidden": true},
            {"name": "App", "source": "launch"},
            {"name": "Tests", "source": "launch"},
            {"name": "Rust: x", "source": "detected"},
        ], "compounds": [{"name": "Both"}]});
        assert_eq!(chosen(&m, Some("Tests")).as_deref(), Some("Tests"));
        assert_eq!(chosen(&m, Some("Rust: x")).as_deref(), Some("Rust: x"));
        // A compound, a hidden one or one gone from launch.json is not run: launch.json's first shown is.
        assert_eq!(chosen(&m, Some("Both")).as_deref(), Some("App"));
        assert_eq!(chosen(&m, Some("Secret")).as_deref(), Some("App"));
        assert_eq!(chosen(&m, Some("Gone")).as_deref(), Some("App"));
        assert_eq!(chosen(&m, None).as_deref(), Some("App"));
        let detected =
            json!({"configurations": [{"name": "A", "source": "detected"}, {"name": "B", "source": "detected"}]});
        assert_eq!(chosen(&detected, None), None);
    }
}
