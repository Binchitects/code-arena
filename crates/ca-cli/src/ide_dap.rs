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
//! The debug sessions:
//!
//! - `debug_start{name, asked?, client?, inputs?, context?}` [T] starts a launch configuration, or each of a
//!   compound's, with its debug adapter (`start`): the folder must be trusted, every `${input:id}` (of the
//!   configurations and of their preLaunchTasks) answered, the adapter here, fewer than eight sessions running.
//!   The preLaunchTask runs first (to its end; a background one until it is ready), then the adapter is started
//!   (over its standard input and output, at the port it is told to listen on, or at the configuration's
//!   `debugServer`). Answered with `debug_started{name, asked, client, id, adapter, kind, configuration, compound,
//!   notes, path}` for each session (the window that asked makes the handshake: initialize, launch or attach,
//!   configurationDone), or `debug_needs{name, asked, client, inputs}` (sent again with `inputs: {id: answer}`; a
//!   pickProcess input has its `options`), `debug_untrusted{name, asked, client}` or `debug_failed{name, asked,
//!   client, kind, error, install?, adapter?}` (`kind`: `bad`, `no_adapter`, `too_many`, `task`,
//!   `adapter_failed`).
//! - `dap_send{id, client?, msg}` [T]: a Debug Adapter Protocol message for the session's adapter (`session`).
//!   The adapter's messages come as `dap_msg{id, client, msg}`: a response with the `client` that asked and its
//!   own number, an event for every window (`client` null). `debug_state{id, name, state, error}` says each change
//!   of a session's state (`starting`, `running`, `stopped`, `ended`).
//! - `debug_stop{id}` [T] ends a session (terminate, disconnect, then kill) and forgets it: `debug_stop{id, ok}`.
//! - `debug_sessions{asked?}` [T] → `debug_sessions{asked, items}`: each session's snapshot, what a window that
//!   comes back shows it from (`session::Relay::snapshot`).
//! - `debug_source{id, path}` [T] → `debug_source{id, path, text | error}`: a file the session's adapter named (a
//!   stack's, a breakpoint's), or one in the folder, read to be shown read-only.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

pub mod adapters;
pub mod configs;
pub mod run;
pub mod session;
mod start;

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use session::Sessions;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("debug_adapters", Rule::Turn),
        ("run_configs", Rule::Turn),
        ("processes", Rule::Turn),
        ("run_start", Rule::Turn),
        ("run_stop", Rule::Turn),
        ("debug_start", Rule::Turn),
        ("dap_send", Rule::Turn),
        ("debug_stop", Rule::Turn),
        ("debug_sessions", Rule::Turn),
        ("debug_source", Rule::Turn),
    ];

    /// The runs and the sessions stop when the folder's trust is taken back or the IDE ends (which waits for the
    /// sessions to end), and the sessions of another folder when one is opened.
    fn start(sh: &Shared) {
        crate::ide_trust::on_stop(&sh.kept, "ide_dap", |sh, _| run::stop_all(sh));
        crate::ide_trust::on_stop(&sh.kept, "dap", |sh: &Shared, why| {
            let s = sh.kept.of::<Sessions>();
            match why {
                crate::ide_trust::Why::Quit => s.stop_all(None),
                crate::ide_trust::Why::Revoked => drop(std::thread::spawn(move || s.stop_all(None))),
            }
        });
        let (s, root) = (sh.kept.of::<Sessions>(), sh.workspace.root().to_path_buf());
        std::thread::spawn(move || s.stop_all(Some(&root)));
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, m) = (sh.clone(), m.clone());
        let id = m["id"].as_str().unwrap_or("").to_string();
        let sessions = sh.kept.of::<Sessions>();
        match kind(&m) {
            "run_start" => {
                tokio::spawn(run::start(sh, m));
                return true;
            }
            "run_stop" => {
                tokio::task::spawn_blocking(move || run::stop(&sh, &m));
                return true;
            }
            "debug_start" => {
                tokio::spawn(start::asked(sh, m));
                return true;
            }
            "dap_send" => {
                let client = m["client"].as_str();
                match sessions.find(&id) {
                    Some(s) => s.window_said(client, m["msg"].clone()),
                    None if m["msg"]["type"] == "request" => {
                        let msg = &m["msg"];
                        let why = format!("There is no debug session {id}.");
                        let answer = json!({"seq": 0, "type": "response", "request_seq": msg["seq"],
                            "command": msg["command"], "success": false, "message": why});
                        send(&sh.out, json!({"type": "dap_msg", "id": id, "client": client, "msg": answer}));
                    }
                    None => {}
                }
                return true;
            }
            "debug_stop" => {
                tokio::task::spawn_blocking(move || {
                    let ok = sessions.stop(&id);
                    send(&sh.out, json!({"type": "debug_stop", "id": id, "ok": ok}));
                });
                return true;
            }
            "debug_sessions" => {
                let items: Vec<Value> = sessions.list().iter().map(|s| s.snapshot()).collect();
                send(&sh.out, json!({"type": "debug_sessions", "asked": m["asked"], "items": items}));
                return true;
            }
            "debug_source" => {
                tokio::task::spawn_blocking(move || send(&sh.out, start::source(&sh, &m)));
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

/// The environment a debug adapter runs in, and the program it starts with it: the person's, as a terminal's is,
/// without the keys Code Arena reads (`ide_vars::NEVER`).
pub fn debuggee_env() -> Vec<(OsString, OsString)> {
    debuggee_env_of(std::env::vars_os())
}

/// [`debuggee_env`] of the environment given.
fn debuggee_env_of(env: impl Iterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)> {
    env.filter(|(k, _)| k.to_str().is_none_or(|k| !crate::ide_vars::NEVER.contains(&k))).collect()
}

/// The folder's runs and the debug sessions, as jobs: `debug:run:NAME` and `debug:session:ID`.
pub(crate) fn jobs(sh: &Shared) -> Vec<ca_core::job::Job> {
    let mut all = run::jobs(sh);
    for s in sh.kept.of::<Sessions>().list() {
        all.push(session_job(&s.id, &s.snapshot(), &s.launch.root.display().to_string()));
    }
    all
}

/// A debug session as its job, from what its snapshot says.
fn session_job(id: &str, v: &Value, folder: &str) -> ca_core::job::Job {
    use ca_core::job::{Job, Kind, State};
    let (state, result) = match (v["state"].as_str(), v["error"].as_str(), v["exit_code"].as_i64()) {
        (Some("ended"), Some(e), _) => (State::Failed, Some(e.to_string())),
        (Some("ended"), None, Some(c)) if c != 0 => (State::Failed, Some(format!("exit code {c}"))),
        (Some("ended"), _, _) => (State::Completed, None),
        _ => (State::Running, None),
    };
    let mut j = Job::new(Kind::Debug, &format!("session:{id}"), v["name"].as_str().unwrap_or(""), state);
    j.scope.folder = folder.to_string();
    j.result = result;
    j
}

/// The `debugAdapters` setting (the person's own only: a project's settings never name a program to run).
pub fn setting(sh: &Shared) -> Value {
    crate::ide_settings::current(sh).ide("debugAdapters", None)
}

/// An adapter as found for this folder, or why there is none.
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
