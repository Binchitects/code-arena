//! Run and debug: the debug adapters, the launch configurations, and the processes a configuration may attach to.
//!
//! - `debug_adapters{asked?}` [T] is answered with `debug_adapters{asked, items}`: each adapter of the catalog
//!   (`adapters::CATALOG`: gdb, lldb-dap, netcoredbg, debugpy, Delve, js-debug) as `{id, name, types, found, path,
//!   version, listens, reason, install}`; `reason` says why one is not here and `install` how to get it.
//! - `run_configs{asked?}` [T] is answered with `run_configs{asked, configurations, compounds, errors, trusted,
//!   build}`: launch.json's configurations then the detected ones, each `{name, type, request, source, program,
//!   pre_launch_task, post_debug_task, hidden, group, order, line, adapter, supported, reason, notes}` (a detected
//!   one also has its `configuration`, what Add Configuration writes); the compounds `{name, configurations,
//!   pre_launch_task, stop_all, hidden, line}`; what in launch.json could not be read; whether the folder is
//!   trusted; its build configuration (Debug or Release).
//! - `processes{asked?}` [T] is answered with `processes{asked, items: [{pid, name, command}]}`, what
//!   `${command:pickProcess}` offers.
//!
//! - `run_start{name, inputs?, context?, allow?}` [T] and `run_stop{terminal}` [T]: Run Without Debugging, the
//!   configuration as a plain program in a terminal of its own ([`run`] says how and what is answered).
//!
//! `asked` comes back as it was sent, so the face knows what it listed them for. Nothing of the folder's runs to
//! answer any of them: launch.json and the project's files are read, the adapters found outside the folder are
//! asked their versions. A configuration is made ready to start by [`configs::resolve`] (its variables, inputs and
//! envFile) and [`adapters::translate`] (its adapter's words), with the adapter from [`adapters::find`].
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

pub mod adapters;
pub mod configs;
pub mod run;

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[
            ("debug_adapters", Rule::Turn),
            ("run_configs", Rule::Turn),
            ("processes", Rule::Turn),
            ("run_start", Rule::Turn),
            ("run_stop", Rule::Turn),
        ];

    fn start(sh: &Shared) {
        crate::ide_trust::on_revoke(&sh.kept, "ide_dap", run::stop_all);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, m) = (sh.clone(), m.clone());
        match kind(&m) {
            "run_start" => {
                tokio::spawn(run::start(sh, m));
                return true;
            }
            "run_stop" => {
                tokio::task::spawn_blocking(move || run::stop(&sh, &m));
                return true;
            }
            _ => {}
        }
        let reply: fn(&Shared, &Value) -> Value = match kind(&m) {
            "debug_adapters" => adapters_message,
            "run_configs" => configs_message,
            "processes" => |_, m| json!({"type": "processes", "asked": m["asked"], "items": processes()}),
            _ => return false,
        };
        tokio::task::spawn_blocking(move || send(&sh.out, reply(&sh, &m)));
        true
    }
}

/// The environment's names an adapter is found and checked with: none of the driver's keys.
pub fn passed_env() -> Vec<(OsString, OsString)> {
    const MORE: &[&str] = &["GOBIN", "GOPATH", "VIRTUAL_ENV", "PYTHONPATH"];
    let mut env = ca_tools::formatters::passed_env(std::env::vars_os());
    env.extend(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| MORE.contains(&k))));
    env
}

/// The `debugAdapters` setting (the person's own only: a project's settings never name a program to run).
pub fn setting(sh: &Shared) -> Value {
    crate::ide_settings::current(sh).ide("debugAdapters", None)
}

/// An adapter as found for this folder, or why there is none.
#[allow(dead_code)] // For a debug session's start (`debug_start`), which builds on this.
pub fn find(sh: &Shared, id: &str) -> Result<adapters::Found, String> {
    let (env, home) = (passed_env(), dirs::home_dir());
    let (root, data) = (sh.workspace.root(), &sh.paths.data);
    let trusted = crate::ide_trust::trusted(data, root);
    let look = adapters::Look { root, data, home: home.as_deref(), env: &env, trusted };
    let own = setting(sh);
    adapters::find(id, own.get(id).filter(|v| !v.is_null()), &look, &sh.side.kept.of::<adapters::Versions>())
}

fn adapters_message(sh: &Shared, m: &Value) -> Value {
    let (env, home) = (passed_env(), dirs::home_dir());
    let (root, data) = (sh.workspace.root(), &sh.paths.data);
    let trusted = crate::ide_trust::trusted(data, root);
    let look = adapters::Look { root, data, home: home.as_deref(), env: &env, trusted };
    let items = adapters::list(&setting(sh), &look, &sh.side.kept.of::<adapters::Versions>());
    json!({"type": "debug_adapters", "asked": m["asked"], "items": items})
}

fn configs_message(sh: &Shared, m: &Value) -> Value {
    let (data, root) = (&sh.paths.data, sh.workspace.root());
    let build = crate::ide_tasks::build_of(data, root);
    let trusted = crate::ide_trust::trusted(data, root);
    let launch = configs::load(root, &build);
    let mut out = listed(&launch, root, trusted);
    out["type"] = json!("run_configs");
    out["asked"] = m["asked"].clone();
    out["trusted"] = json!(trusted);
    out["build"] = json!(build);
    out
}

/// A folder's configurations as the window lists them (`configurations`, `compounds`, `errors`).
pub fn listed(launch: &configs::Launch, root: &Path, trusted: bool) -> Value {
    let configurations: Vec<Value> = launch
        .configs
        .iter()
        .map(|c| {
            let s = |k: &str| c.configuration.get(k).and_then(Value::as_str);
            let presentation = &c.configuration.get("presentation").cloned().unwrap_or(Value::Null);
            let t = adapters::translate(&c.configuration, root, trusted);
            let mut v = json!({
                "name": c.name,
                "type": s("type"),
                "request": s("request"),
                "source": c.source,
                "program": s("program"),
                "pre_launch_task": s("preLaunchTask"),
                "post_debug_task": s("postDebugTask"),
                "hidden": c.hidden(),
                "group": presentation["group"],
                "order": presentation["order"],
                "line": c.line,
                "adapter": t.as_ref().ok().map(|t| t.adapter),
                "supported": t.is_ok(),
                "reason": t.as_ref().err().map(|e| e.text()),
                "notes": t.as_ref().map(|t| t.notes.clone()).unwrap_or_default(),
            });
            if c.source == configs::DETECTED {
                v["configuration"] = Value::Object(c.configuration.clone());
            }
            v
        })
        .collect();
    let compounds: Vec<Value> = launch
        .compounds
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "configurations": c.configurations,
                "pre_launch_task": c.pre_launch_task,
                "stop_all": c.stop_all,
                "hidden": c.hidden,
                "line": c.line,
            })
        })
        .collect();
    json!({"configurations": configurations, "compounds": compounds, "errors": launch.errors})
}

// ---------------------------------------------------------------------------------------------------------------
// Processes

/// The most processes listed.
const MOST_PROCESSES: usize = 2000;
/// The longest command line kept of one.
const MOST_COMMAND: usize = 300;

/// The processes of this computer, the newest first: what `${command:pickProcess}` offers.
pub fn processes() -> Vec<Value> {
    if cfg!(target_os = "linux") { from_proc(Path::new("/proc")) } else { from_ps() }
}

fn cut(s: &str) -> String {
    match s.char_indices().nth(MOST_COMMAND) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// The processes of a /proc folder: each numbered folder's `comm` (its name) and `cmdline` (its words, NUL
/// between them). A kernel thread has no command line: it is not listed.
pub fn from_proc(proc: &Path) -> Vec<Value> {
    let mut pids: Vec<u32> = std::fs::read_dir(proc)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok()))
        .collect();
    pids.sort_by(|a, b| b.cmp(a));
    let mut out = Vec::new();
    for pid in pids {
        let dir = proc.join(pid.to_string());
        let Ok(raw) = std::fs::read(dir.join("cmdline")) else { continue };
        let words: Vec<String> =
            raw.split(|b| *b == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect();
        if words.is_empty() {
            continue;
        }
        let name = std::fs::read_to_string(dir.join("comm")).map(|n| n.trim().to_string()).unwrap_or_default();
        let name = if name.is_empty() {
            Path::new(&words[0]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            name
        };
        out.push(json!({"pid": pid, "name": name, "command": cut(&words.join(" "))}));
        if out.len() >= MOST_PROCESSES {
            break;
        }
    }
    out
}

/// The processes as `ps` lists them, where there is no /proc.
fn from_ps() -> Vec<Value> {
    let Ok(o) = std::process::Command::new("ps").args(["-axo", "pid=,comm=,args="]).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&o.stdout);
    let mut out: Vec<Value> = text
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let pid: u32 = words.next()?.parse().ok()?;
            let comm = words.next()?;
            let name = Path::new(comm).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let command = words.collect::<Vec<_>>().join(" ");
            Some(json!({"pid": pid, "name": name, "command": cut(&command)}))
        })
        .collect();
    out.reverse();
    out.truncate(MOST_PROCESSES);
    out
}

/// The processes as the options of a pickProcess input (`[{label, value, description}]`, as the window's
/// `tasks_run::ask_of` reads them).
pub fn pick_options(items: &[Value]) -> Vec<Value> {
    items
        .iter()
        .map(|p| {
            json!({
                "label": p["name"],
                "value": p["pid"].to_string(),
                "description": format!("{}  {}", p["pid"], p["command"].as_str().unwrap_or("")),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
