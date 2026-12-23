//! A debug session's start (`debug_start`): which configurations, whether all they need is there, their
//! preLaunchTasks, then their adapters. And a source the adapter named read for the window (`debug_source`).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::adapters::{self, Found};
use super::configs::{self, Unready};
use super::session::{self, Launch, Sessions};
use crate::ide_ext::{Shared, send};
use crate::{ide_tasks, ide_vars};

/// The most of a source file read for the window.
const MOST_SOURCE: u64 = 5 * 1024 * 1024;

/// An adapter found, or why there is none and how to get it.
pub type Finding = Result<Found, (String, String)>;

/// One configuration made ready to start.
pub struct Member {
    pub name: String,
    pub adapter: &'static str,
    pub kind: &'static str,
    pub configuration: Map<String, Value>,
    pub notes: Vec<String>,
    pub pre_launch_task: Option<String>,
    /// The adapter found (none when the configuration names a `debugServer`).
    pub found: Option<Found>,
    pub server: Option<u16>,
}

/// What a start is: its configurations, and the compound's own preLaunchTask.
pub struct Plan {
    pub compound: Option<String>,
    /// Whether the compound's sessions stop together.
    pub stop_all: bool,
    pub task: Option<String>,
    pub members: Vec<Member>,
}

/// Why a start does not begin: the reply's type and what it says.
#[derive(Debug, PartialEq)]
pub struct Refusal(pub &'static str, pub Value);

fn failed(kind: &str, error: &str) -> Refusal {
    Refusal("debug_failed", json!({"kind": kind, "error": error}))
}

/// `debug_start`: what it starts, then each session in turn, its preLaunchTask first.
pub async fn asked(sh: Shared, m: Value) {
    let reply = |kind: &str, mut v: Value| {
        v["type"] = json!(kind);
        v["name"] = m["name"].clone();
        v["asked"] = m["asked"].clone();
        v["client"] = m["client"].clone();
        send(&sh.out, v);
    };
    let planned = {
        let (sh, m) = (sh.clone(), m.clone());
        tokio::task::spawn_blocking(move || plan(&sh, &m)).await
    };
    let plan = match planned {
        Ok(Ok(p)) => p,
        Ok(Err(Refusal(kind, v))) => return reply(kind, v),
        Err(_) => return,
    };
    let inputs = m["inputs"].as_object().cloned().unwrap_or_default();
    let tasks = plan.task.iter().chain(plan.members.iter().filter_map(|m| m.pre_launch_task.as_ref()));
    let mut ran: Vec<&String> = Vec::new();
    for label in tasks {
        if ran.contains(&label) {
            continue;
        }
        ran.push(label);
        if let Err(e) = ide_tasks::run_before_debug(&sh, label, &inputs, &m["context"]).await {
            let error = format!("The preLaunchTask '{label}' did not end well: {e}");
            return reply("debug_failed", json!({"kind": "task", "error": error, "task": label}));
        }
    }
    let sessions = sh.kept.of::<Sessions>();
    for member in plan.members {
        if sessions.running() >= session::MOST {
            return reply("debug_failed", json!({"kind": "too_many", "error": session::too_many()}));
        }
        let root = sh.workspace.root().to_path_buf();
        let (found, server) = (member.found.clone(), member.server);
        let opened = tokio::task::spawn_blocking(move || match (server, found) {
            (Some(port), _) => session::open_server(port),
            (None, Some(f)) => session::open(&f, &root, &super::debuggee_env()),
            (None, None) => Err(std::io::Error::other("No debug adapter was found.")),
        })
        .await;
        let conn = match opened {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                let error = format!("The debug adapter for '{}' did not start: {e}", member.name);
                return reply(
                    "debug_failed",
                    json!({"kind": "adapter_failed", "error": error, "adapter": member.adapter}),
                );
            }
            Err(_) => return,
        };
        let launch = Launch {
            name: member.name.clone(),
            adapter: member.adapter.to_string(),
            kind: member.kind.to_string(),
            configuration: member.configuration.clone(),
            compound: plan.compound.clone(),
            stop_all: plan.stop_all,
            client: m["client"].as_str().map(String::from),
            asked: m["asked"].clone(),
            root: sh.workspace.root().to_path_buf(),
        };
        match sessions.begin(launch, conn, Some(sh.side.clone()), sh.out.clone()) {
            Ok(s) => reply(
                "debug_started",
                json!({
                    "name": member.name,
                    "id": s.id,
                    "adapter": member.adapter,
                    "kind": member.kind,
                    "configuration": member.configuration,
                    "compound": plan.compound,
                    "stop_all": plan.stop_all,
                    "notes": member.notes,
                    "path": member.found.as_ref().map(|f| f.path.clone()),
                }),
            ),
            Err(e) => return reply("debug_failed", json!({"kind": "too_many", "error": e})),
        }
    }
}

/// What a `debug_start` would start, or why it does not.
fn plan(sh: &Shared, m: &Value) -> Result<Plan, Refusal> {
    let (data, root) = (&sh.paths.data, sh.workspace.root());
    if !crate::ide_trust::trusted(data, root) {
        return Err(Refusal("debug_untrusted", json!({})));
    }
    let build = ide_tasks::build_of(data, root);
    let launch = configs::load(root, &build);
    let name = m["name"].as_str().unwrap_or("");
    let settings = crate::ide_settings::current(sh);
    let config = |key: &str| {
        let setting = ca_settings::ide_schema::ALL.iter().find(|s| s.key == key)?;
        Some(settings.resolve(setting).0).filter(|v| !v.is_null())
    };
    let given = m["inputs"].as_object().cloned().unwrap_or_default();
    let c = &m["context"];
    let file = c["file"].as_str().filter(|f| !f.is_empty()).map(|f| root.join(f).display().to_string());
    let selected = c["selected"].as_str().unwrap_or("");
    let cx = ide_vars::Ctx {
        folder: root,
        file: file.as_deref(),
        line: c["line"].as_u64(),
        selected,
        build: &build,
        inputs: &given,
        env: &ide_vars::process_env,
        config: &config,
    };
    let found = |id: &str| super::find(sh, id).map_err(|e| (e, adapters::install(id, data)));
    let running = sh.kept.of::<Sessions>().running();
    let task_needs = |label: &str| ide_tasks::needs_before_debug(root, &build, label, &given);
    plan_of(&launch, name, &cx, root, running, &found, &task_needs)
}

/// The plan of a start, from launch.json as read and the adapters as found: the pure part of [`plan`].
pub fn plan_of(
    launch: &configs::Launch,
    name: &str,
    cx: &ide_vars::Ctx,
    root: &Path,
    running: usize,
    found: &dyn Fn(&str) -> Finding,
    task_needs: &dyn Fn(&str) -> Result<Vec<Value>, String>,
) -> Result<Plan, Refusal> {
    let compound = launch.compounds.iter().find(|c| c.name == name);
    let (names, task): (Vec<String>, Option<String>) = match compound {
        Some(c) => (c.configurations.clone(), c.pre_launch_task.clone()),
        None if launch.find(name).is_some() => (vec![name.to_string()], None),
        None => return Err(failed("bad", &format!("There is no launch configuration '{name}'."))),
    };
    if names.is_empty() {
        return Err(failed("bad", &format!("The compound '{name}' names no configuration.")));
    }
    if running + names.len() > session::MOST {
        return Err(failed("too_many", &session::too_many()));
    }
    let mut needs: Vec<Value> = Vec::new();
    let add = |more: Vec<Value>, needs: &mut Vec<Value>| {
        for n in more {
            if !needs.iter().any(|x| x["id"] == n["id"]) {
                needs.push(n);
            }
        }
    };
    let mut resolved = Vec::new();
    for n in &names {
        let raw = launch.find(n).map(|c| c.configuration.clone()).unwrap_or_default();
        let label = raw.get("preLaunchTask").and_then(Value::as_str).map(String::from);
        if let Some(l) = &label {
            add(task_needs(l).map_err(|e| failed("task", &e))?, &mut needs);
        }
        match configs::resolve(launch, n, cx) {
            Ok(c) => resolved.push((n.clone(), c, label)),
            Err(Unready::Needs(more)) => add(more, &mut needs),
            Err(Unready::Error(e)) => return Err(failed("bad", &e)),
        }
    }
    if let Some(l) = &task {
        add(task_needs(l).map_err(|e| failed("task", &e))?, &mut needs);
    }
    if !needs.is_empty() {
        for n in needs.iter_mut().filter(|n| n["type"] == "pickProcess") {
            n["options"] = json!(super::pick_options(&super::processes()));
        }
        return Err(Refusal("debug_needs", json!({"inputs": needs})));
    }
    let mut members = Vec::new();
    for (n, c, label) in resolved {
        let server = match c.get("debugServer") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().filter(|p| (1..65536).contains(p)) {
                Some(p) => Some(p as u16),
                None => {
                    return Err(failed(
                        "bad",
                        "\"debugServer\" is the port (1 to 65535) of a debug adapter listening on 127.0.0.1.",
                    ));
                }
            },
        };
        let t = adapters::translate(&c, root, true).map_err(|e| failed("bad", e.text()))?;
        let found = match (server, &t.program) {
            (Some(_), _) => None,
            (None, Some(own)) => Some(named_gdb(own, root)?),
            (None, None) => match found(t.adapter) {
                Ok(f) => Some(f),
                Err((error, install)) => {
                    return Err(Refusal(
                        "debug_failed",
                        json!({"kind": "no_adapter", "error": error, "install": install, "adapter": t.adapter}),
                    ));
                }
            },
        };
        members.push(Member {
            name: n,
            adapter: t.adapter,
            kind: t.kind,
            configuration: t.configuration,
            notes: t.notes,
            pre_launch_task: label,
            found,
            server,
        });
    }
    Ok(Plan {
        compound: compound.map(|c| c.name.clone()),
        stop_all: compound.is_some_and(|c| c.stop_all),
        task,
        members,
    })
}

/// The gdb a configuration names (cppdbg's `miDebuggerPath`): a path is the folder's, a name is looked for on
/// PATH (as cppdbg does).
fn named_gdb(own: &str, root: &Path) -> Result<Found, Refusal> {
    let named = Path::new(own).is_absolute() || own.contains('/') || own.contains('\\');
    let program: Option<PathBuf> = if named {
        Some(root.join(own)).filter(|p| p.is_file())
    } else {
        let path = super::passed_env().into_iter().find(|(k, _)| k == "PATH").map(|(_, v)| v);
        path.and_then(|p| std::env::split_paths(&p).map(|d| d.join(own)).find(|p| p.is_file()))
    };
    let Some(program) = program else {
        let error =
            format!("{own} (the configuration's miDebuggerPath) is not {}.", if named { "there" } else { "on PATH" });
        return Err(Refusal("debug_failed", json!({"kind": "no_adapter", "error": error, "adapter": "gdb"})));
    };
    Ok(Found {
        id: "gdb",
        path: program.display().to_string(),
        program,
        args: vec!["-q".into(), "-i".into(), "dap".into()],
        env: Vec::new(),
        port: None,
        version: None,
    })
}

/// `debug_source`: a file the session's adapter named, or one in the folder, as text.
pub fn source(sh: &Shared, m: &Value) -> Value {
    let (id, path) = (m["id"].as_str().unwrap_or(""), m["path"].as_str().unwrap_or(""));
    let mut v = json!({"type": "debug_source", "id": id, "path": path});
    match read_source(sh, id, path) {
        Ok(text) => v["text"] = json!(text),
        Err(e) => v["error"] = json!(e),
    }
    v
}

fn read_source(sh: &Shared, id: &str, path: &str) -> Result<String, String> {
    let p = Path::new(path);
    let whole: PathBuf = p.components().collect();
    let in_folder = p.is_absolute() && whole.starts_with(sh.workspace.root());
    let named = sh.kept.of::<Sessions>().find(id).is_some_and(|s| s.named(&whole));
    if !p.is_absolute() || !(named || in_folder) {
        return Err(format!("{path} was not named by the debug session."));
    }
    let meta = std::fs::metadata(&whole).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path} is not a file."));
    }
    if meta.len() > MOST_SOURCE {
        return Err(format!("{path} is larger than 5 MB."));
    }
    let bytes = std::fs::read(&whole).map_err(|e| format!("{path} cannot be read: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests;
