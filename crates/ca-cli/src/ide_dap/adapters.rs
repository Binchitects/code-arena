//! The debug adapters Code Arena can start, where each is found, and a launch configuration put in the words of
//! the adapter that serves its type. An adapter is looked for in the `debugAdapters` setting first, then in the
//! data folder (`adapters/ID/current`), then in PATH's full folders, then where its usual installs put it. Nothing
//! is installed: one that is missing says how to get it. Each program found is asked its version once for as long
//! as it is unchanged (gdb must be 14 or later: its adapter came then); one the setting names is taken as given,
//! and a program in the folder is run to list them only when the folder is trusted.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use ca_tools::formatters::{self, Gate, Plan, Runner};
use serde_json::{Map, Value, json};

use crate::ide_vars;

/// In an adapter's arguments: the port it is told to listen on (it is then reached over TCP on 127.0.0.1).
pub const PORT: &str = "${port}";

/// The longest a version check runs.
const CHECK_LIMIT: Duration = Duration::from_secs(5);

/// One of the debug adapters Code Arena knows.
#[derive(Debug)]
pub struct Kind {
    pub id: &'static str,
    pub name: &'static str,
    /// The launch.json types it serves.
    pub types: &'static [&'static str],
}

pub const CATALOG: &[Kind] = &[
    Kind { id: "gdb", name: "GDB", types: &["cppdbg", "gdb"] },
    Kind { id: "lldb-dap", name: "LLDB", types: &["cppdbg", "lldb", "codelldb", "lldb-dap", "lldb-vscode"] },
    Kind { id: "netcoredbg", name: "netcoredbg (.NET)", types: &["coreclr"] },
    Kind { id: "debugpy", name: "debugpy (Python)", types: &["python", "debugpy"] },
    Kind { id: "dlv", name: "Delve (Go)", types: &["go"] },
    Kind { id: "js-debug", name: "js-debug (Node.js)", types: &["node", "pwa-node"] },
];

pub fn kind(id: &str) -> Option<&'static Kind> {
    CATALOG.iter().find(|k| k.id == id)
}

/// The launch.json types no adapter here serves, and why.
pub fn unsupported(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "cppvsdbg" => {
            "Microsoft's Windows debugger (vsdbg) may be used with Microsoft's own products only: debug MSVC builds in \
             Visual Studio, or build with MinGW or clang and use cppdbg with gdb or lldb."
        }
        "chrome" | "msedge" | "pwa-chrome" | "pwa-msedge" => "Debugging in a browser is not supported here.",
        "node-terminal" => "A JavaScript Debug Terminal is VS Code's own: use a node configuration.",
        "extensionHost" | "pwa-extensionHost" => "VS Code's extension host runs only in VS Code.",
        "java" => "There is no Java debug adapter here.",
        _ => return None,
    })
}

/// How a person gets the adapter, for the window to show when it is missing.
pub fn install(id: &str, data: &Path) -> String {
    let own = data.join("adapters").join(id).join("current");
    let own = own.display();
    match id {
        "gdb" => {
            "Install gdb 14 or later, built with Python (apt install gdb, dnf install gdb, brew install gdb, MSYS2: \
                  pacman -S mingw-w64-ucrt-x86_64-gdb), or name it in the settings: \"debugAdapters\": {\"gdb\": \
                  {\"command\": [\"/path/to/gdb\", \"-i\", \"dap\"]}}."
                .into()
        }
        "lldb-dap" => "Install LLVM 18 or later, which has lldb-dap (apt install lldb-18, brew install llvm; Xcode 16 \
                       has it too), or name it in the settings: \"debugAdapters\": {\"lldb-dap\": {\"command\": \
                       [\"/path/to/lldb-dap\"]}}."
            .into(),
        "netcoredbg" => format!(
            "Unpack a netcoredbg release (github.com/Samsung/netcoredbg/releases) into {own}, or name it in the \
             settings: \"debugAdapters\": {{\"netcoredbg\": {{\"command\": [\"/path/to/netcoredbg\", \
             \"--interpreter=vscode\"]}}}}."
        ),
        "debugpy" => "Install debugpy for your Python: python3 -m pip install debugpy (in your project's virtual \
                      environment, or for the python3 on PATH)."
            .into(),
        "dlv" => "Install Delve: go install github.com/go-delve/delve/cmd/dlv@latest (it lands in ~/go/bin).".into(),
        "js-debug" => format!(
            "Unpack a js-debug-dap release (github.com/microsoft/vscode-js-debug/releases) into {own}; it needs node \
             18 or later on PATH."
        ),
        _ => String::new(),
    }
}

/// An entry of the `debugAdapters` setting: the command that starts it, or the port of one already listening on
/// 127.0.0.1; or what is wrong with it.
#[derive(Debug, PartialEq)]
pub enum Own {
    Command(Vec<String>),
    Port(u16),
    Wrong(String),
}

impl Own {
    pub fn of(v: &Value) -> Own {
        if let Some(c) = v["command"].as_array() {
            let words: Vec<String> =
                c.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).collect();
            if !words.is_empty() && words.len() == c.len() {
                return Own::Command(words);
            }
        }
        if let Some(p) = v["port"].as_u64().filter(|p| (1..65536).contains(p)) {
            return Own::Port(p as u16);
        }
        Own::Wrong(
            "give \"command\" (the program and its arguments, \"${port}\" where it takes a port to listen on) or \
             \"port\" (an adapter already listening on 127.0.0.1)"
                .into(),
        )
    }
}

/// An adapter found here, ready to start.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: &'static str,
    /// The program and its arguments ([`PORT`] where it is told a port to listen on); empty for [`Found::port`].
    pub program: PathBuf,
    pub args: Vec<String>,
    /// What its environment adds.
    pub env: Vec<(String, String)>,
    /// The port of one already listening on 127.0.0.1 (the setting's `port`).
    pub port: Option<u16>,
    /// Where it was found, for the person.
    pub path: String,
    pub version: Option<String>,
}

impl Found {
    /// Whether it is told a port to listen on, and reached over TCP.
    pub fn listens(&self) -> bool {
        self.args.iter().any(|a| a.contains(PORT))
    }
}

/// Where programs are looked for.
pub struct Look<'a> {
    pub root: &'a Path,
    pub data: &'a Path,
    pub home: Option<&'a Path>,
    pub env: &'a [(OsString, OsString)],
    /// Whether the folder is trusted: a program in it may run.
    pub trusted: bool,
}

/// A program that may be the adapter.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

impl Look<'_> {
    fn var(&self, name: &str) -> Option<&OsString> {
        self.env.iter().find(|(k, v)| k.to_str() == Some(name) && !v.is_empty()).map(|(_, v)| v)
    }

    /// A program found in PATH's full folders ("." or "bin" in PATH would find the project's own program).
    fn on_path(&self, name: &str) -> Option<PathBuf> {
        formatters::on_path(name, self.var("PATH"))
    }

    /// A program as a full path: as given when it is one, else found on PATH; a relative path is none.
    pub fn locate(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') || program.contains('\\') || Path::new(program).is_absolute() {
            let p = Path::new(program);
            return (p.is_absolute() && p.is_file()).then(|| p.to_path_buf());
        }
        self.on_path(program).or_else(|| if cfg!(windows) { self.on_path(&exe(program)) } else { None })
    }

    /// Where the adapter may be, in the order looked: the data folder, PATH, then the usual installs (debugpy: the
    /// project's virtual environment first). A program in the folder only when it is trusted: listing the adapters
    /// runs what is found.
    pub fn candidates(&self, k: &Kind) -> Vec<Candidate> {
        let current = self.data.join("adapters").join(k.id).join("current");
        let programs = |name: &str, known: Vec<PathBuf>| -> Vec<PathBuf> {
            let mut all =
                vec![current.join("bin").join(exe(name)), current.join(exe(name)), current.join(name).join(exe(name))];
            all.retain(|p| p.is_file());
            all.extend(self.on_path(&exe(name)));
            all.extend(known.into_iter().filter(|p| p.is_file()));
            all
        };
        let with = |paths: Vec<PathBuf>, args: &[&str]| -> Vec<Candidate> {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            paths.into_iter().map(|program| Candidate { program, args: args.clone(), env: Vec::new() }).collect()
        };
        let mut out = match k.id {
            "gdb" => with(
                programs("gdb", vec!["/opt/homebrew/bin/gdb".into(), "/usr/local/bin/gdb".into()]),
                &["-q", "-i", "dap"],
            ),
            "lldb-dap" => {
                let mut paths = programs("lldb-dap", Vec::new());
                paths.extend(programs("lldb-vscode", Vec::new()));
                paths.extend(self.versioned("lldb-dap"));
                let mut llvm: Vec<PathBuf> = ["/usr/lib", "/usr/local/opt", "/opt/homebrew/opt"]
                    .iter()
                    .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
                    .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("llvm")))
                    .collect();
                llvm.sort_by(|a, b| b.cmp(a));
                paths.extend(llvm.iter().map(|d| d.join("bin").join("lldb-dap")).filter(|p| p.is_file()));
                for apple in [
                    "/Applications/Xcode.app/Contents/Developer/usr/bin/lldb-dap",
                    "/Library/Developer/CommandLineTools/usr/bin/lldb-dap",
                ] {
                    paths.extend(Some(PathBuf::from(apple)).filter(|p| p.is_file()));
                }
                with(paths, &[])
            }
            "netcoredbg" => with(programs("netcoredbg", Vec::new()), &["--interpreter=vscode"]),
            "dlv" => {
                let home = self.home.map(|h| h.join("go").join("bin").join(exe("dlv")));
                let known: Vec<PathBuf> = [
                    self.var("GOBIN").map(|d| PathBuf::from(d).join(exe("dlv"))),
                    self.var("GOPATH").map(|d| PathBuf::from(d).join("bin").join(exe("dlv"))),
                    home,
                ]
                .into_iter()
                .flatten()
                .collect();
                let listen = format!("--listen=127.0.0.1:{PORT}");
                with(programs("dlv", known), &["dap", &listen])
            }
            "debugpy" => {
                // The project's own environment first (in a trusted folder), then the one activated, then PATH's.
                let bin = if cfg!(windows) { "Scripts" } else { "bin" };
                let mut pythons: Vec<PathBuf> = Vec::new();
                if self.trusted {
                    pythons.extend([".venv", "venv"].map(|v| self.root.join(v).join(bin).join(exe("python"))));
                }
                pythons.extend(self.var("VIRTUAL_ENV").map(|v| PathBuf::from(v).join(bin).join(exe("python"))));
                pythons.extend(["python3", "python"].iter().filter_map(|n| self.on_path(&exe(n))));
                pythons.retain(|p| p.is_file());
                pythons.dedup();
                let mut out = Vec::new();
                // A debugpy unpacked in the data folder runs on the first Python found.
                if current.join("debugpy").is_dir()
                    && let Some(p) = pythons.first()
                {
                    out.push(Candidate {
                        program: p.clone(),
                        args: vec!["-m".into(), "debugpy.adapter".into()],
                        env: vec![("PYTHONPATH".into(), current.display().to_string())],
                    });
                }
                out.extend(with(pythons, &["-m", "debugpy.adapter"]));
                out
            }
            "js-debug" => {
                let script = [
                    current.join("src").join("dapDebugServer.js"),
                    current.join("js-debug").join("src").join("dapDebugServer.js"),
                ]
                .into_iter()
                .find(|s| s.is_file());
                match (script, self.on_path(&exe("node"))) {
                    (Some(s), Some(node)) => {
                        vec![Candidate {
                            program: node,
                            args: vec![s.display().to_string(), PORT.into(), "127.0.0.1".into()],
                            env: Vec::new(),
                        }]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        out.retain(|c| self.trusted || !c.program.starts_with(self.root));
        out
    }

    /// lldb-dap-19, lldb-dap-18 … in PATH's folders, as LLVM's Debian packages name them, the newest first.
    fn versioned(&self, name: &str) -> Vec<PathBuf> {
        let folders: Vec<PathBuf> = self
            .var("PATH")
            .map(|p| std::env::split_paths(p).filter(|d| d.is_absolute()).collect())
            .unwrap_or_default();
        let mut found: Vec<(u32, PathBuf)> = Vec::new();
        for d in folders {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if let Some(n) = file.strip_prefix(name).and_then(|r| r.strip_prefix('-')).and_then(|n| n.parse().ok())
                {
                    found.push((n, e.path()));
                }
            }
        }
        found.sort_by_key(|a| std::cmp::Reverse(a.0));
        found.into_iter().map(|(_, p)| p).collect()
    }
}

/// How a candidate is checked: the arguments it is run with.
fn check_args(id: &str) -> Vec<&'static str> {
    match id {
        "debugpy" => vec!["-c", "import debugpy; print(debugpy.__version__)"],
        "dlv" => vec!["version"],
        _ => vec!["--version"],
    }
}

fn major(version: &str) -> u32 {
    version.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0)
}

/// What a check's answer says: the version, or why the candidate will not do. `out` is its output, or the reason
/// it could not run.
pub fn judge(id: &str, program: &Path, out: Result<String, String>) -> Result<Option<String>, String> {
    let p = program.display();
    match (id, out) {
        ("gdb", Ok(text)) => match formatters::version_in(&text) {
            Some(v) if major(&v) >= 14 => Ok(Some(v)),
            Some(v) => Err(format!("{p} is gdb {v}: its debug adapter (gdb -i dap) needs gdb 14 or later.")),
            None => Err(format!("{p} did not say its version.")),
        },
        ("debugpy", Ok(text)) => match formatters::version_in(&text) {
            Some(v) => Ok(Some(v)),
            None => Err(format!("debugpy is not installed for {p}.")),
        },
        ("debugpy", Err(_)) => Err(format!("debugpy is not installed for {p}.")),
        ("js-debug", Ok(text)) => match formatters::version_in(&text) {
            Some(v) if major(&v) >= 18 => Ok(Some(v)),
            _ => Err(format!("js-debug needs node 18 or later; {p} is {}.", text.trim())),
        },
        (_, Ok(text)) => Ok(formatters::version_in(&text)),
        (_, Err(e)) => Err(e),
    }
}

/// What the candidates said when checked, by program, its time and its arguments: asked once for as long as the
/// program is unchanged.
#[derive(Default)]
pub struct Versions(Mutex<HashMap<String, Result<Option<String>, String>>>);

impl Versions {
    /// A candidate's version, or why it will not do; asked in the data folder (a Python run in the project would
    /// import the project's own modules first).
    pub fn of(&self, id: &str, c: &Candidate, look: &Look) -> Result<Option<String>, String> {
        let args = check_args(id);
        let time = std::fs::metadata(&c.program).and_then(|m| m.modified()).ok();
        let key = format!("{id}\n{}\n{time:?}\n{:?}", c.program.display(), c.env);
        if let Some(known) = self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return known.clone();
        }
        let _ = std::fs::create_dir_all(look.data);
        let gate = Gate::default();
        let mut env = look.env.to_vec();
        env.extend(c.env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
        let runner = Runner { sandbox: None, env, gate: &gate };
        let plan = Plan {
            name: c.program.display().to_string(),
            program: c.program.clone(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: look.data.to_path_buf(),
            timeout: CHECK_LIMIT,
            mirror: None,
            copies: Vec::new(),
            readable: vec![c.program.clone()],
        };
        let got = judge(id, &c.program, runner.run(&plan, "").map_err(|e| e.message));
        // debugpy is installed into a Python that stays as it was: one not found is asked again next time.
        if got.is_ok() || id != "debugpy" {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(key, got.clone());
        }
        got
    }
}

/// The adapter with this id as found here, or why there is none. `own` is its entry in the `debugAdapters`
/// setting, if any.
pub fn find(id: &str, own: Option<&Value>, look: &Look, versions: &Versions) -> Result<Found, String> {
    let k = kind(id).ok_or_else(|| format!("There is no debug adapter '{id}'."))?;
    let found = |c: Candidate, version: Option<String>| Found {
        id: k.id,
        path: c.program.display().to_string(),
        program: c.program,
        args: c.args,
        env: c.env,
        port: None,
        version,
    };
    if let Some(own) = own {
        return match Own::of(own) {
            Own::Wrong(problem) => Err(format!("\"debugAdapters\".\"{id}\" in the settings: {problem}.")),
            Own::Port(port) => Ok(Found {
                id: k.id,
                program: PathBuf::new(),
                args: Vec::new(),
                env: Vec::new(),
                port: Some(port),
                path: format!("127.0.0.1:{port}"),
                version: None,
            }),
            Own::Command(words) => match look.locate(&words[0]) {
                Some(program) => Ok(found(Candidate { program, args: words[1..].to_vec(), env: Vec::new() }, None)),
                None => Err(format!(
                    "{} (\"debugAdapters\" in the settings) is not there: give its full path, or a name on PATH.",
                    words[0]
                )),
            },
        };
    }
    let mut first = None;
    for c in look.candidates(k) {
        match versions.of(id, &c, look) {
            Ok(v) => return Ok(found(c, v)),
            Err(e) => first = first.or(Some(e)),
        }
    }
    Err(first.unwrap_or_else(|| format!("{} is not here.", k.name)))
}

/// Every adapter of the catalog as the window lists them: `{id, name, types, found, path, version, listens,
/// reason, install}`.
pub fn list(setting: &Value, look: &Look, versions: &Versions) -> Vec<Value> {
    CATALOG
        .iter()
        .map(|k| {
            let got = find(k.id, setting.get(k.id).filter(|v| !v.is_null()), look, versions);
            let ok = got.as_ref().ok();
            json!({
                "id": k.id,
                "name": k.name,
                "types": k.types,
                "found": ok.is_some(),
                "path": ok.map(|f| f.path.clone()),
                "version": ok.and_then(|f| f.version.clone()),
                "listens": ok.is_some_and(|f| f.listens() || f.port.is_some()),
                "reason": got.as_ref().err(),
                "install": if ok.is_some() { Value::Null } else { json!(install(k.id, look.data)) },
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// A configuration in its adapter's words

/// A launch configuration put in the words of the adapter that runs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Translated {
    /// The adapter's id in [`CATALOG`].
    pub adapter: &'static str,
    /// The type it is told (initialize's `adapterID`).
    pub kind: &'static str,
    pub configuration: Map<String, Value>,
    /// What was changed or left out, for the person.
    pub notes: Vec<String>,
    /// The adapter program the configuration names (cppdbg's `miDebuggerPath`, in a trusted folder only).
    pub program: Option<String>,
}

/// Why a configuration is not translated.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// A type no adapter here serves, and why.
    Unsupported(String),
    /// One that cannot run as written.
    Bad(String),
}

impl Refused {
    pub fn text(&self) -> &str {
        match self {
            Refused::Unsupported(s) | Refused::Bad(s) => s,
        }
    }
}

/// VS Code's own keys, not the adapter's.
const VS_CODE_ONLY: &[&str] = &[
    "preLaunchTask",
    "postDebugTask",
    "presentation",
    "internalConsoleOptions",
    "debugServer",
    "serverReadyAction",
    "windows",
    "linux",
    "osx",
    "envFile",
];

/// A configuration (its variables put in already, or not: only its shape is read) in the words of the adapter that
/// serves its type. `root` is the folder (a launch's `cwd` when it gives none); `trusted`: an adapter program the
/// configuration names may run.
pub fn translate(configuration: &Map<String, Value>, root: &Path, trusted: bool) -> Result<Translated, Refused> {
    let s = |k: &str| configuration.get(k).and_then(Value::as_str);
    let kind = s("type").ok_or_else(|| Refused::Bad("The configuration has no \"type\".".into()))?;
    if let Some(why) = unsupported(kind) {
        return Err(Refused::Unsupported(why.into()));
    }
    let request = s("request").unwrap_or("");
    if !matches!(request, "launch" | "attach") {
        return Err(Refused::Bad("The configuration's \"request\" is \"launch\" or \"attach\".".into()));
    }
    let mut c = configuration.clone();
    for k in VS_CODE_ONLY {
        c.remove(*k);
    }
    if request == "launch" && !c.contains_key("cwd") {
        c.insert("cwd".into(), json!(root.display().to_string()));
    }
    let mut notes = Vec::new();
    let mut program = None;
    let (adapter, dap) = match kind {
        "cppdbg" => {
            let mode = s("MIMode").unwrap_or(if cfg!(target_os = "macos") { "lldb" } else { "gdb" });
            if mode == "lldb" {
                c = cppdbg_to_lldb(&c, &mut notes);
                ("lldb-dap", "lldb-dap")
            } else {
                c = cppdbg_to_gdb(&c, &mut notes);
                if let Some(gdb) = s("miDebuggerPath").filter(|p| !p.is_empty()) {
                    if trusted {
                        program = Some(gdb.to_string());
                    } else {
                        notes.push(format!(
                            "miDebuggerPath ({gdb}) is used only in a trusted folder: the gdb found here runs instead."
                        ));
                    }
                }
                ("gdb", "gdb")
            }
        }
        "gdb" => {
            // The Native Debug extension's words for the same.
            if !c.contains_key("program")
                && let Some(t) = c.remove("target")
            {
                c.insert("program".into(), t);
            }
            if !c.contains_key("args")
                && let Some(Value::String(a)) = c.remove("arguments")
            {
                c.insert("args".into(), json!(a.split_whitespace().collect::<Vec<_>>()));
            }
            ("gdb", "gdb")
        }
        "lldb" | "codelldb" => {
            c = codelldb_to_lldb(&c, &mut notes)?;
            ("lldb-dap", "lldb-dap")
        }
        "lldb-dap" | "lldb-vscode" => ("lldb-dap", "lldb-dap"),
        "coreclr" => {
            if c.remove("console").is_some_and(|v| v != "internalConsole") {
                notes.push("console: the program's output goes to the Debug Console.".into());
            }
            ("netcoredbg", "coreclr")
        }
        "python" | "debugpy" => ("debugpy", "debugpy"),
        "go" => ("dlv", "go"),
        "node" | "pwa-node" => ("js-debug", "pwa-node"),
        other => return Err(Refused::Unsupported(format!("No debug adapter here serves \"{other}\" configurations."))),
    };
    c.insert("type".into(), json!(dap));
    scrub(&mut c);
    Ok(Translated { adapter, kind: dap, configuration: c, notes, program })
}

/// What every C and C++ adapter takes as cppdbg has it.
fn common(c: &Map<String, Value>) -> Map<String, Value> {
    ["name", "type", "request", "program", "args", "cwd"]
        .iter()
        .filter_map(|k| c.get(*k).map(|v| (k.to_string(), v.clone())))
        .collect()
}

/// cppdbg's `[{name, value}]` as an object.
fn env_of(environment: &[Value]) -> Map<String, Value> {
    environment
        .iter()
        .filter_map(|e| {
            let name = e["name"].as_str().filter(|n| !n.is_empty())?;
            Some((name.to_string(), json!(e["value"].as_str().unwrap_or(""))))
        })
        .collect()
}

/// An environment object as lldb-dap's `"NAME=value"` strings.
fn pairs(env: &Map<String, Value>) -> Value {
    json!(
        env.iter()
            .map(|(k, v)| format!("{k}={}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
            .collect::<Vec<_>>()
    )
}

/// cppdbg (the C/C++ extension's) for gdb's own adapter.
fn cppdbg_to_gdb(c: &Map<String, Value>, notes: &mut Vec<String>) -> Map<String, Value> {
    let mut gdb = common(c);
    if let Some(e) = c.get("environment").and_then(Value::as_array) {
        gdb.insert("env".into(), Value::Object(env_of(e)));
    }
    if c.get("stopAtEntry") == Some(&json!(true)) {
        gdb.insert("stopAtBeginningOfMainSubprogram".into(), json!(true));
    }
    if let Some(pid) = c.get("processId") {
        gdb.insert("pid".into(), pid.clone());
    }
    if c.get("setupCommands").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
        notes.push("setupCommands are not run: gdb's own debug adapter takes no commands.".into());
    }
    if let Some(remote) = c.get("miDebuggerServerAddress").and_then(Value::as_str) {
        // cppdbg reaches a gdbserver from a launch; gdb's own adapter does it by attaching.
        gdb.insert("request".into(), json!("attach"));
        gdb.insert("target".into(), json!(remote));
        notes.push(format!("miDebuggerServerAddress: the session attaches to the gdbserver at {remote}."));
    }
    gdb
}

/// cppdbg with MIMode lldb, for lldb-dap.
fn cppdbg_to_lldb(c: &Map<String, Value>, notes: &mut Vec<String>) -> Map<String, Value> {
    let mut lldb = common(c);
    if let Some(e) = c.get("environment").and_then(Value::as_array) {
        lldb.insert("env".into(), pairs(&env_of(e)));
    }
    if c.get("stopAtEntry") == Some(&json!(true)) {
        lldb.insert("stopOnEntry".into(), json!(true));
    }
    if let Some(pid) = c.get("processId") {
        lldb.insert("pid".into(), pid.clone());
    }
    if let Some(setup) = c.get("setupCommands").and_then(Value::as_array) {
        let commands: Vec<&str> = setup.iter().filter_map(|s| s["text"].as_str()).collect();
        lldb.insert("initCommands".into(), json!(commands));
    }
    if c.contains_key("miDebuggerPath") {
        notes.push("miDebuggerPath is for gdb: lldb-dap runs instead.".into());
    }
    lldb
}

/// CodeLLDB's lldb configurations, for lldb-dap.
fn codelldb_to_lldb(c: &Map<String, Value>, notes: &mut Vec<String>) -> Result<Map<String, Value>, Refused> {
    if c.contains_key("cargo") && !c.contains_key("program") {
        return Err(Refused::Bad(
            "CodeLLDB's \"cargo\" builds are not run here: build first (a preLaunchTask), and give the \"program\"."
                .into(),
        ));
    }
    let mut lldb = c.clone();
    lldb.remove("cargo");
    if let Some(env) = c.get("env").and_then(Value::as_object) {
        lldb.insert("env".into(), pairs(env));
    }
    if let Some(Value::String(line)) = c.get("args") {
        lldb.insert("args".into(), json!(line.split_whitespace().collect::<Vec<_>>()));
    }
    if let Some(map) = c.get("sourceMap").and_then(Value::as_object) {
        lldb.insert("sourceMap".into(), json!(map.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()));
    }
    for key in ["terminal", "console", "expressions", "sourceLanguages"] {
        if lldb.remove(key).is_some() {
            notes.push(format!("{key} is CodeLLDB's own: left out."));
        }
    }
    Ok(lldb)
}

/// The keys Code Arena reads never reach the program debugged, whatever the configuration says.
fn scrub(c: &mut Map<String, Value>) {
    match c.get_mut("env") {
        Some(Value::Object(env)) => env.retain(|k, _| !ide_vars::NEVER.contains(&k.as_str())),
        Some(Value::Array(pairs)) => pairs.retain(|p| {
            let name = p.as_str().and_then(|s| s.split_once('=')).map(|(k, _)| k).unwrap_or("");
            !ide_vars::NEVER.contains(&name)
        }),
        _ => {}
    }
}
