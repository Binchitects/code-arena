//! The run configurations: `.vscode/launch.json`'s (its configurations for this system, its compounds and inputs,
//! what in it could not be read), then those the project's files give (detected) under names launch.json does not
//! use. Nothing is run to find them, and a configuration's variables are not put in here: that is [`resolve`]'s,
//! when one is started.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::{ide_tasks, ide_vars};

/// Where a configuration comes from.
pub const LAUNCH: &str = "launch";
pub const DETECTED: &str = "detected";

/// The file, as the person reads its name.
#[allow(dead_code)] // For a debug session's start (`debug_start`), which builds on this.
pub const SHOWN: &str = ".vscode/launch.json";

/// One run configuration, as launch.json writes it (its block for this system laid over it).
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: String,
    /// [`LAUNCH`] or [`DETECTED`].
    pub source: &'static str,
    pub configuration: Map<String, Value>,
    /// Its line in launch.json, from 1 (none for a detected one).
    pub line: Option<usize>,
}

impl Config {
    fn text(&self, key: &str) -> Option<&str> {
        self.configuration.get(key).and_then(Value::as_str)
    }

    /// `presentation.hidden`: not offered in the configuration pick.
    pub fn hidden(&self) -> bool {
        self.configuration.get("presentation").and_then(|p| p.get("hidden")).and_then(Value::as_bool) == Some(true)
    }
}

/// A launch.json compound: configurations started together.
#[derive(Clone, Debug, PartialEq)]
pub struct Compound {
    pub name: String,
    pub configurations: Vec<String>,
    pub pre_launch_task: Option<String>,
    /// `stopAll`: stopping one stops them all.
    pub stop_all: bool,
    pub hidden: bool,
    pub line: Option<usize>,
}

/// What a folder's run configurations are.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub configs: Vec<Config>,
    pub compounds: Vec<Compound>,
    /// launch.json's `inputs`, as written.
    pub inputs: Vec<Value>,
    pub errors: Vec<String>,
}

impl Launch {
    pub fn find(&self, name: &str) -> Option<&Config> {
        self.configs.iter().find(|c| c.name == name)
    }
}

/// An object with its block for this system laid over it, objects within merged (as VS Code's launch.json is).
fn for_os(v: &Map<String, Value>, os: &str) -> Map<String, Value> {
    fn lay(into: &mut Map<String, Value>, over: &Map<String, Value>) {
        for (k, v) in over {
            match (into.get_mut(k), v) {
                (Some(Value::Object(was)), Value::Object(more)) => lay(was, more),
                _ => {
                    into.insert(k.clone(), v.clone());
                }
            }
        }
    }
    let mut out = v.clone();
    if let Some(over) = v.get(os).and_then(Value::as_object) {
        lay(&mut out, over);
    }
    for k in ["windows", "osx", "linux"] {
        out.remove(k);
    }
    out
}

/// The line, from 1, where an object named `name` starts (its `"name": "..."`), for the errors and the view.
fn line_of(text: &str, name: &str) -> Option<usize> {
    let quoted = serde_json::to_string(name).ok()?;
    text.lines().position(|l| l.contains("\"name\"") && l.contains(&quoted)).map(|n| n + 1)
}

/// A launch.json read: its configurations for this system (`os`: windows, osx or linux), compounds, inputs, and
/// what in it could not be taken.
pub fn parse(text: &str, os: &str) -> Launch {
    let mut out = Launch::default();
    let v = match ca_settings::jsonc::parse(text) {
        Ok(v) => v,
        Err(e) => {
            out.errors.push(format!("launch.json could not be read: {e}"));
            return out;
        }
    };
    let Some(top) = v.as_object() else {
        out.errors.push("launch.json is not an object.".into());
        return out;
    };
    for (n, raw) in top.get("configurations").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(raw) = raw.as_object() else {
            out.errors.push(format!("launch.json, configuration {}: it is not an object.", n + 1));
            continue;
        };
        let c = for_os(raw, os);
        let Some(name) = c.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) else {
            out.errors.push(format!("launch.json, configuration {}: it has no \"name\".", n + 1));
            continue;
        };
        let line = line_of(text, &name);
        let typed = c.get("type").and_then(Value::as_str).is_some_and(|t| !t.is_empty());
        let request = c.get("request").and_then(Value::as_str);
        if !typed || !matches!(request, Some("launch" | "attach")) {
            out.errors.push(format!(
                "launch.json, configuration '{name}': it needs a \"type\", and a \"request\" (launch or attach)."
            ));
            continue;
        }
        if out.find(&name).is_some() {
            out.errors.push(format!("launch.json: two configurations are named '{name}': the first is used."));
            continue;
        }
        out.configs.push(Config { name, source: LAUNCH, configuration: c, line });
    }
    for (n, raw) in top.get("compounds").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(name) = raw["name"].as_str().filter(|s| !s.is_empty()) else {
            out.errors.push(format!("launch.json, compound {}: it has no \"name\".", n + 1));
            continue;
        };
        // A compound names a configuration by its name, or as {name, folder} in a multi-root workspace.
        let names: Vec<String> = raw["configurations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().or_else(|| c["name"].as_str()).map(str::to_string))
            .collect();
        let line = line_of(text, name);
        let missing: Vec<&String> = names.iter().filter(|m| out.find(m).is_none()).collect();
        for m in missing {
            out.errors.push(format!("launch.json, compound '{name}': '{m}' is no configuration."));
        }
        if names.is_empty() {
            out.errors.push(format!("launch.json, compound '{name}': it names no \"configurations\"."));
        }
        out.compounds.push(Compound {
            name: name.to_string(),
            configurations: names,
            pre_launch_task: raw["preLaunchTask"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            stop_all: raw["stopAll"] == true,
            hidden: raw["presentation"]["hidden"] == true,
            line,
        });
    }
    out.inputs = top.get("inputs").and_then(Value::as_array).cloned().unwrap_or_default();
    out
}

/// The folder's configurations: launch.json's (read whole, at most 1 MB), then those found that it does not name.
/// A preLaunchTask or postDebugTask that names no task (tasks.json's or one found) is in the errors.
pub fn load(root: &Path, build: &str) -> Launch {
    let file = root.join(".vscode").join("launch.json");
    let mut launch = match std::fs::metadata(&file) {
        Ok(m) if m.len() > 1 << 20 => {
            Launch { errors: vec!["launch.json is larger than 1 MB: it is not read.".into()], ..Launch::default() }
        }
        Ok(_) => parse(&std::fs::read_to_string(&file).unwrap_or_default(), ide_tasks::os_key()),
        Err(_) => Launch::default(),
    };
    let tasks: Vec<String> = ide_tasks::load(root, build).tasks.into_iter().map(|t| t.label).collect();
    // `${defaultBuildTask}` and the like name a task only when it runs.
    let missing = |t: &&str| !t.is_empty() && !t.starts_with("${") && !tasks.iter().any(|l| l == t);
    for c in &launch.configs {
        for key in ["preLaunchTask", "postDebugTask"] {
            if let Some(task) = c.text(key).filter(missing) {
                launch.errors.push(format!("launch.json, configuration '{}': its {key} '{task}' is no task.", c.name));
            }
        }
    }
    for c in &launch.compounds {
        if let Some(task) = c.pre_launch_task.as_deref().filter(missing) {
            launch.errors.push(format!("launch.json, compound '{}': its preLaunchTask '{task}' is no task.", c.name));
        }
    }
    for configuration in detect(root, build, &tasks) {
        let name = configuration["name"].as_str().unwrap_or_default().to_string();
        if launch.find(&name).is_none() {
            launch.configs.push(Config { name, source: DETECTED, configuration, line: None });
        }
    }
    launch
}

// ---------------------------------------------------------------------------------------------------------------
// Found in the project's files

/// The most folders one level down looked in (npm's packages, .NET's projects).
const MOST_FOLDERS: usize = 30;
/// The most programs a Makefile's build offers.
const MOST_PROGRAMS: usize = 20;

fn small(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= 1 << 20 => std::fs::read_to_string(path).unwrap_or_default(),
        _ => String::new(),
    }
}

/// The folder and the folders one level down (not hidden, not node_modules, target, bin or obj), as (path, name
/// relative to the folder, "" for the folder itself).
fn folders(root: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut under: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.') && !matches!(n.as_str(), "node_modules" | "target" | "bin" | "obj"))
        .collect();
    under.sort();
    let mut out = vec![(root.to_path_buf(), String::new())];
    out.extend(under.into_iter().take(MOST_FOLDERS).map(|n| (root.join(&n), n)));
    out
}

/// `${workspaceFolder}` or `${workspaceFolder}/dir`.
fn under(dir: &str) -> String {
    if dir.is_empty() { "${workspaceFolder}".into() } else { format!("${{workspaceFolder}}/{dir}") }
}

/// The task a configuration builds with, when the folder has it.
fn task<'a>(tasks: &[String], wanted: &[&'a str]) -> Option<&'a str> {
    wanted.iter().copied().find(|w| tasks.iter().any(|t| t == w))
}

/// An MSBuild property as a project file writes it, when it is a plain value.
fn property(project: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = project.find(&open)? + open.len();
    let end = project[start..].find('<')? + start;
    let v = project[start..end].trim();
    (!v.is_empty() && !v.contains("$(")).then(|| v.to_string())
}

/// Whether a project makes a program to run: an Exe, or a web or worker project; not a test project.
fn runnable(project: &str) -> bool {
    let test =
        project.contains("Microsoft.NET.Test.Sdk") || property(project, "IsTestProject").as_deref() == Some("true");
    let exe = matches!(property(project, "OutputType").as_deref(), Some("Exe" | "WinExe"))
        || project.contains("Sdk=\"Microsoft.NET.Sdk.Web\"")
        || project.contains("Sdk=\"Microsoft.NET.Sdk.Worker\"");
    exe && !test
}

/// The configurations the project's files give: each .NET program, npm's start and dev scripts, the Python file
/// open in the editor, Go's package, Cargo's programs, CMake's executables and the programs a Makefile built.
/// `tasks` are the folder's task labels: a configuration builds first only with a task the folder has.
pub fn detect(root: &Path, build: &str, tasks: &[String]) -> Vec<Map<String, Value>> {
    let release = build == "Release";
    let mut out: Vec<Value> = Vec::new();
    let all = folders(root);
    for (dir, name) in &all {
        let projects = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "csproj" || x == "fsproj") && p.is_file());
        let mut projects: Vec<_> = projects.collect();
        projects.sort();
        for project in projects {
            let text = small(&project);
            if !runnable(&text) {
                continue;
            }
            let stem = project.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let framework = property(&text, "TargetFramework")
                .or_else(|| property(&text, "TargetFrameworks").and_then(|f| f.split(';').next().map(str::to_string)))
                .unwrap_or_else(|| "net8.0".into());
            let assembly = property(&text, "AssemblyName").unwrap_or_else(|| stem.clone());
            let folder = under(name);
            let mut c = json!({
                "name": format!(".NET: {stem}"),
                "type": "coreclr",
                "request": "launch",
                "program": format!("{folder}/bin/${{codeArena.buildConfiguration}}/{framework}/{assembly}.dll"),
                "args": [],
                "cwd": folder,
                "stopAtEntry": false,
                "console": "internalConsole",
            });
            if let Some(t) = task(tasks, &["dotnet: build"]) {
                c["preLaunchTask"] = json!(t);
            }
            out.push(c);
        }
    }
    for (dir, name) in &all {
        let Ok(v) = serde_json::from_str::<Value>(&small(&dir.join("package.json"))) else { continue };
        let runner = if dir.join("pnpm-lock.yaml").is_file() {
            "pnpm"
        } else if dir.join("yarn.lock").is_file() {
            "yarn"
        } else {
            "npm"
        };
        for script in ["start", "dev"].into_iter().filter(|s| v["scripts"].get(*s).is_some()) {
            out.push(json!({
                "name": if name.is_empty() { format!("npm: {script}") } else { format!("npm: {script} - {name}") },
                "type": "node",
                "request": "launch",
                "runtimeExecutable": runner,
                "runtimeArgs": ["run", script],
                "cwd": under(name),
                "console": "integratedTerminal",
            }));
        }
    }
    let has = |n: &str| root.join(n).is_file();
    let python_near = has("pyproject.toml")
        || has("requirements.txt")
        || has("setup.py")
        || std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "py"));
    if python_near {
        let bin = if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" };
        let python = [".venv", "venv"]
            .iter()
            .find(|v| root.join(v).join(bin).is_file())
            .map(|v| format!("${{workspaceFolder}}/{v}/{bin}"));
        let mut c = json!({
            "name": "Python: Current File",
            "type": "debugpy",
            "request": "launch",
            "program": "${file}",
            "console": "integratedTerminal",
        });
        if let Some(p) = python {
            c["python"] = json!(p);
        }
        if release {
            // Release: asserts and `__debug__` blocks off.
            c["pythonArgs"] = json!(["-O"]);
        }
        out.push(c);
    }
    if has("go.mod") {
        let mut c = json!({"name": "Go: Run Package", "type": "go", "request": "launch", "mode": "auto",
            "program": "${workspaceFolder}"});
        if release {
            c["buildFlags"] = json!("-trimpath -ldflags='-s -w'");
        }
        out.push(c);
    }
    if has("Cargo.toml") {
        let profile = if release { "release" } else { "debug" };
        for bin in cargo_bins(&small(&root.join("Cargo.toml")), root) {
            let mut c = json!({
                "name": format!("Cargo: Run {bin}"),
                "type": "lldb",
                "request": "launch",
                "program": format!("${{workspaceFolder}}/target/{profile}/{bin}"),
                "args": [],
                "cwd": "${workspaceFolder}",
            });
            if let Some(t) = task(tasks, &["cargo: build"]) {
                c["preLaunchTask"] = json!(t);
            }
            out.push(c);
        }
    }
    if has("CMakeLists.txt") {
        // The detected "cmake: build" builds into build/; a generator of many configurations puts it a folder down.
        let at = if cfg!(windows) { "build/${codeArena.buildConfiguration}" } else { "build" };
        for target in cmake_executables(&small(&root.join("CMakeLists.txt"))) {
            out.push(native(
                &format!("CMake: {target}"),
                &format!("${{workspaceFolder}}/{at}/{target}"),
                task(tasks, &["cmake: build"]),
            ));
        }
    }
    if ["GNUmakefile", "makefile", "Makefile"].iter().any(|m| has(m)) {
        let build = task(tasks, &["make: build", "make: all"]);
        for program in programs(root) {
            out.push(native(&format!("Make: {program}"), &format!("${{workspaceFolder}}/{program}"), build));
        }
    }
    out.into_iter().filter_map(|v| v.as_object().cloned()).collect()
}

/// A native program's configuration, as VS Code's C/C++ extension writes one.
fn native(name: &str, program: &str, build: Option<&str>) -> Value {
    let mut c = json!({
        "name": name,
        "type": "cppdbg",
        "request": "launch",
        "program": program,
        "args": [],
        "cwd": "${workspaceFolder}",
        "MIMode": if cfg!(target_os = "macos") { "lldb" } else { "gdb" },
    });
    if let Some(b) = build {
        c["preLaunchTask"] = json!(b);
    }
    c
}

/// The programs a Cargo.toml builds: its `[[bin]]`s by name, else its package's when it has `src/main.rs`.
pub fn cargo_bins(text: &str, root: &Path) -> Vec<String> {
    let mut bins: Vec<String> = Vec::new();
    let mut package = None;
    let mut section = String::new();
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            section = l.to_string();
            continue;
        }
        let Some((key, value)) = l.split_once('=') else { continue };
        if key.trim() != "name" {
            continue;
        }
        let value = value.trim().trim_matches('"').to_string();
        match section.as_str() {
            "[[bin]]" if !bins.contains(&value) => bins.push(value),
            "[package]" => package = Some(value),
            _ => {}
        }
    }
    if bins.is_empty()
        && let Some(p) = package
        && root.join("src").join("main.rs").is_file()
    {
        bins.push(p);
    }
    bins
}

/// The targets a CMakeLists.txt's `add_executable` names, each once.
pub fn cmake_executables(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("add_executable") {
        let rest = text[at + i + "add_executable".len()..].trim_start();
        at += i + "add_executable".len();
        let Some(rest) = rest.strip_prefix('(') else { continue };
        let name: String =
            rest.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || "_.+-".contains(*c)).collect();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The programs a Makefile built: executables (ELF, Mach-O or PE by their first bytes, and on Unix with the
/// execute bit) in the folder, build/ and bin/, as paths from the folder.
fn programs(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for dir in ["", "build", "bin"] {
        let d = if dir.is_empty() { root.to_path_buf() } else { root.join(dir) };
        let mut files: Vec<_> = std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files.into_iter().take(500) {
            if executable(&f) {
                let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                out.push(if dir.is_empty() { name } else { format!("{dir}/{name}") });
            }
        }
    }
    out.truncate(MOST_PROGRAMS);
    out
}

fn executable(file: &Path) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(file) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o100 == 0 {
            return false;
        }
    }
    let mut head = [0u8; 4];
    let read = std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head));
    read.is_ok()
        && (head == [0x7F, b'E', b'L', b'F']
            || head[..2] == *b"MZ"
            || head == [0xCF, 0xFA, 0xED, 0xFE]
            || head == [0xCE, 0xFA, 0xED, 0xFE]
            || head == [0xCA, 0xFE, 0xBA, 0xBE])
}

// ---------------------------------------------------------------------------------------------------------------
// A configuration made ready to start

/// What a configuration still needs before it can start, or why it cannot.
#[derive(Debug, PartialEq)]
#[allow(dead_code)] // For a debug session's start (`debug_start`), which builds on this.
pub enum Unready {
    /// The inputs to ask the person for (launch.json's `inputs` as written; `${command:pickProcess}` as
    /// `{id: "command:pickProcess", type: "pickProcess", description}`): sent again with their answers.
    Needs(Vec<Value>),
    /// It cannot start; the reason, for the person.
    Error(String),
}

/// A configuration by name with everything filled in: its variables (`cx`), the person's answers to its inputs,
/// and its envFile under its env (the configuration's own env wins). A compound is no configuration: its
/// configurations are started each.
#[allow(dead_code)] // For a debug session's start (`debug_start`), which builds on this.
pub fn resolve(launch: &Launch, name: &str, cx: &ide_vars::Ctx) -> Result<Map<String, Value>, Unready> {
    let Some(config) = launch.find(name) else {
        if launch.compounds.iter().any(|c| c.name == name) {
            return Err(Unready::Error(format!("'{name}' is a compound: each of its configurations is started.")));
        }
        return Err(Unready::Error(format!("There is no configuration '{name}'.")));
    };
    let raw = Value::Object(config.configuration.clone());
    let mut needed = Vec::new();
    for id in ide_vars::asked_in_value(&raw, ide_vars::AS_WRITTEN) {
        if cx.inputs.get(&id).is_some_and(|v| !v.is_null()) {
            continue;
        }
        if id == ide_vars::PICK_PROCESS {
            needed.push(json!({"id": id, "type": "pickProcess", "description": "Select the process to attach to"}));
            continue;
        }
        match launch.inputs.iter().find(|i| i["id"] == id.as_str()) {
            Some(i) if matches!(i["type"].as_str(), Some("promptString" | "pickString")) => needed.push(i.clone()),
            Some(i) => {
                let kind = i["type"].as_str().unwrap_or("");
                return Err(Unready::Error(format!("The input '{id}' is of the type '{kind}', which is not read.")));
            }
            None => return Err(Unready::Error(format!("The input '{id}' is not in launch.json's \"inputs\"."))),
        }
    }
    if !needed.is_empty() {
        return Err(Unready::Needs(needed));
    }
    let what = |e: String| {
        Unready::Error(format!("{} ('{name}'): {e}", if config.source == LAUNCH { SHOWN } else { "The configuration" }))
    };
    let Value::Object(mut c) = ide_vars::expand_value(&raw, cx, ide_vars::AS_WRITTEN).map_err(what)? else {
        return Err(Unready::Error("The configuration is not an object.".into()));
    };
    // An attach's process, picked or written, is a number.
    for key in ["processId", "pid"] {
        if let Some(Value::String(s)) = c.get(key)
            && let Ok(n) = s.trim().parse::<u64>()
        {
            c.insert(key.into(), json!(n));
        }
    }
    if let Some(file) = c.remove("envFile").and_then(|f| f.as_str().map(str::to_string)).filter(|f| !f.is_empty()) {
        let path = cx.folder.join(&file);
        let text = match std::fs::metadata(&path) {
            Ok(m) if m.len() > 1 << 20 => return Err(what(format!("its envFile {file} is larger than 1 MB."))),
            Ok(_) => std::fs::read_to_string(&path).map_err(|e| what(format!("its envFile {file}: {e}")))?,
            Err(_) => return Err(what(format!("its envFile {} is not there.", path.display()))),
        };
        let mut env: Map<String, Value> = env_file(&text).into_iter().map(|(k, v)| (k, json!(v))).collect();
        if let Some(own) = c.get("env").and_then(Value::as_object) {
            env.extend(own.clone());
        }
        c.insert("env".into(), Value::Object(env));
    }
    Ok(c)
}

/// A .env file's variables: NAME=value lines, `export` before it allowed, the quotes around a value dropped (a
/// double-quoted one reads `\n`), `#` comments.
#[allow(dead_code)] // For a debug session's start (`debug_start`), which builds on this.
pub fn env_file(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for raw in text.lines() {
        let mut l = raw.trim();
        if let Some(rest) = l.strip_prefix("export ") {
            l = rest.trim_start();
        }
        let Some((name, value)) = l.split_once('=') else { continue };
        let name = name.trim();
        if l.starts_with('#') || name.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value[1..value.len() - 1].replace("\\n", "\n").replace("\\\"", "\"")
        } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            value[1..value.len() - 1].to_string()
        } else {
            value.split(" #").next().unwrap_or("").trim_end().to_string()
        };
        out.retain(|(k, _)| k != name);
        out.push((name.to_string(), value));
    }
    out
}
