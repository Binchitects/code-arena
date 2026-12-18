//! Benchmark mode: a run that is repeatable and keeps to the task. Off by default, and then nothing here changes
//! what a run does or what the model is sent. On (`--benchmark` with `-p`, or `CODE_ARENA_BENCHMARK=1`):
//!
//! - the model has no web tools (`web_fetch`, `web_search`, Code Arena's own or an MCP server's) and no browser;
//! - no memory is read, offered or written, and the Arena's skills, agents and chat sync are not asked;
//! - nothing asks whether a newer Code Arena exists;
//! - `CODE_ARENA_SEED` and `CODE_ARENA_TEMPERATURE` go to the model where its provider takes them;
//! - the sandbox settings are the ones set (nothing here turns the sandbox off or on: inside a container with no
//!   sandbox of its own, `tools.sandbox` is the setting that says what holds), and the result says which they were.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

pub const ENV: &str = "CODE_ARENA_BENCHMARK";
pub const SEED_ENV: &str = "CODE_ARENA_SEED";
pub const TEMPERATURE_ENV: &str = "CODE_ARENA_TEMPERATURE";

static FLAG: AtomicBool = AtomicBool::new(false);
static SANDBOX: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The `tools.sandbox` setting the run had, for its record.
pub fn note_sandbox(setting: &str) {
    let _ = SANDBOX.set(setting.to_string());
}

/// `--benchmark` was given.
pub fn set(on: bool) {
    if on {
        FLAG.store(true, Ordering::Relaxed);
    }
}

fn truthy(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), Some("1" | "true" | "yes" | "on"))
}

/// Whether this run is a benchmark run.
pub fn on() -> bool {
    FLAG.load(Ordering::Relaxed) || truthy(std::env::var(ENV).ok().as_deref())
}

/// The temperature and the seed to ask of the model (none when not a benchmark run, or none was set).
pub fn sampling() -> Option<ca_llm::sampling::Sampling> {
    if !on() {
        return None;
    }
    sampling_from(std::env::var(SEED_ENV).ok().as_deref(), std::env::var(TEMPERATURE_ENV).ok().as_deref())
}

pub fn sampling_from(seed: Option<&str>, temperature: Option<&str>) -> Option<ca_llm::sampling::Sampling> {
    let s = ca_llm::sampling::Sampling {
        temperature: temperature.and_then(|t| t.trim().parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0),
        seed: seed.and_then(|v| v.trim().parse::<i64>().ok()),
    };
    (!s.is_empty()).then_some(s)
}

/// Whether the model may be given a tool of this name in a benchmark run: not one that reads the web.
pub fn allows_tool(name: &str) -> bool {
    let base = name.rsplit("__").next().unwrap_or(name);
    !matches!(base, "web_fetch" | "web_search")
}

/// Takes the web tools out of a list of tools.
pub fn without_web(tools: &mut Vec<std::sync::Arc<dyn ca_tools::Tool>>) {
    tools.retain(|t| allows_tool(&t.def().name));
}

/// What joins later, without the web tools.
pub fn later_without_web(
    mut later: tokio::sync::mpsc::UnboundedReceiver<ca_agent::Joined>,
) -> tokio::sync::mpsc::UnboundedReceiver<ca_agent::Joined> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(mut j) = later.recv().await {
            without_web(&mut j.tools);
            without_web(&mut j.deferred);
            if tx.send(j).is_err() {
                break;
            }
        }
    });
    rx
}

/// What the result object says of the mode (only in a benchmark run): the mode, the sandbox setting as set, whether
/// the process is in a container, and the seed and temperature asked of the model (requested: a provider of another
/// kind may take only one, or neither).
pub fn record() -> Value {
    let s = sampling();
    json!({
        "mode": "benchmark",
        "sandbox_setting": SANDBOX.get(),
        "in_container": in_container(),
        "temperature_requested": s.and_then(|s| s.temperature),
        "seed_requested": s.and_then(|s| s.seed),
    })
}

/// Whether this process runs in a container (Docker's marker file, or Podman's).
pub fn in_container() -> bool {
    std::path::Path::new("/.dockerenv").exists() || std::path::Path::new("/run/.containerenv").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_unless_asked_and_a_word_of_the_environment_turns_it_on() {
        assert!(!truthy(None) && !truthy(Some("")) && !truthy(Some("0")) && !truthy(Some("no")));
        assert!(truthy(Some("1")) && truthy(Some(" true ")));
    }

    #[test]
    fn a_seed_and_a_temperature_are_read_and_a_bad_one_is_left_out() {
        assert_eq!(sampling_from(None, None), None);
        let s = sampling_from(Some("42"), Some("0.2")).expect("both");
        assert_eq!((s.seed, s.temperature), (Some(42), Some(0.2)));
        assert_eq!(sampling_from(Some("x"), Some("-1")), None, "neither is a number to ask for");
        assert_eq!(sampling_from(Some("7"), Some("hot")).map(|s| (s.seed, s.temperature)), Some((Some(7), None)));
    }

    #[test]
    fn the_web_tools_are_the_ones_it_takes_away() {
        for gone in ["web_fetch", "web_search", "mcp__arena__web_search", "mcp__x__web_fetch"] {
            assert!(!allows_tool(gone), "{gone}");
        }
        for kept in ["read_file", "run_shell", "mcp__x__search_issues", "web_fetcher", "remember"] {
            assert!(allows_tool(kept), "{kept}");
        }
    }

    #[test]
    fn this_test_run_is_not_a_benchmark_run() {
        // The default: nothing is set, no sampling is asked, and the mode says nothing of itself.
        if std::env::var_os(ENV).is_none() {
            assert!(!on());
            assert_eq!(sampling(), None);
        }
    }
}
