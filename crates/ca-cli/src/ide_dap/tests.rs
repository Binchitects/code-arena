use std::path::Path;

use serde_json::{Map, Value, json};

use super::adapters::{self, Own, Refused};
#[cfg(unix)]
use super::adapters::{Candidate, Look, Versions};
use super::configs::{self, Unready};
use super::*;
use crate::ide_vars;

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("an object")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
    std::fs::write(path, text).expect("write");
}

/// A program of this script, made runnable. A shell of its own writes it, not this process: a file this process held
/// open for writing is open too in every child another test's thread forks meanwhile, until that child execs, and
/// running the script then fails with "Text file busy".
#[cfg(unix)]
fn program(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
    let wrote = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$2" > "$1""#, "sh"])
        .arg(path)
        .arg(script)
        .status()
        .expect("sh");
    assert!(wrote.success(), "{wrote}");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("mode");
}

/// What a resolve reads its variables from: the folder, a file open, the answers.
fn resolved(launch: &configs::Launch, name: &str, root: &Path, inputs: Value) -> Result<Map<String, Value>, Unready> {
    let inputs = inputs.as_object().cloned().unwrap_or_default();
    let env = |n: &str| ide_vars::process_env(n).filter(|_| n == "HOME_FAKE");
    let config = |_: &str| None;
    let cx = ide_vars::Ctx {
        folder: root,
        file: Some("/w/src/app.py"),
        line: Some(3),
        selected: "",
        build: "Release",
        inputs: &inputs,
        env: &env,
        config: &config,
    };
    configs::resolve(launch, name, &cx)
}

#[test]
fn a_launch_json_is_read_with_its_comments_system_blocks_compounds_and_errors() {
    let text = r#"{
        // As VS Code writes it.
        "version": "0.2.0",
        "configurations": [
            {
                "name": "App",
                "type": "debugpy",
                "request": "launch",
                "program": "${file}",
                "env": {"A": "1", "B": "2"},
                "linux": {"env": {"B": "linux"}, "program": "main.py"},
                "presentation": {"hidden": true, "group": "py", "order": 2},
            },
            {"name": "App", "type": "go", "request": "launch"},
            {"name": "No request", "type": "go"},
            {"type": "go", "request": "launch"},
            {"name": "Attach", "type": "cppdbg", "request": "attach", "processId": "${command:pickProcess}"},
        ],
        "compounds": [
            {"name": "Both", "configurations": ["App", {"name": "Attach"}, "Gone"], "stopAll": true,
             "preLaunchTask": "build"},
        ],
        "inputs": [{"id": "who", "type": "promptString"}],
    }"#;
    let l = configs::parse(text, "linux");
    let names: Vec<&str> = l.configs.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["App", "Attach"]);
    let app = &l.configs[0];
    assert_eq!(app.configuration["env"], json!({"A": "1", "B": "linux"}));
    assert_eq!(app.configuration["program"], "main.py");
    assert!(!app.configuration.contains_key("linux"));
    assert!(app.hidden());
    assert_eq!(app.line, Some(6));
    assert_eq!(l.compounds.len(), 1);
    let both = &l.compounds[0];
    assert_eq!(both.configurations, ["App", "Attach", "Gone"]);
    assert!(both.stop_all);
    assert_eq!(both.pre_launch_task.as_deref(), Some("build"));
    assert_eq!(l.inputs.len(), 1);
    let errors = l.errors.join("\n");
    assert!(errors.contains("two configurations are named 'App'"), "{errors}");
    assert!(errors.contains("'No request': it needs a \"type\", and a \"request\""), "{errors}");
    assert!(errors.contains("configuration 4: it has no \"name\""), "{errors}");
    assert!(errors.contains("'Gone' is no configuration"), "{errors}");
    let bad = configs::parse("{ \"configurations\": [", "linux");
    assert!(bad.errors[0].starts_with("launch.json could not be read"), "{:?}", bad.errors);
}

#[test]
fn a_configuration_is_resolved_with_its_variables_inputs_process_and_env_file() {
    let d = tempfile::tempdir().expect("temp");
    let root = d.path();
    write(&root.join(".env"), "# comment\nexport A=from-file\nB=\"two\\nlines\"\nC='kept # this'\nD=plain # gone\n");
    let text = r#"{"configurations": [
        {"name": "Run", "type": "debugpy", "request": "launch", "program": "${file}",
         "args": ["${input:who}", "${codeArena.buildConfiguration}", "${config:codeArena.buildConfiguration}"],
         "envFile": "${workspaceFolder}/.env", "env": {"A": "own"}, "preLaunchTask": "${file}"},
        {"name": "Attach", "type": "cppdbg", "request": "attach", "program": "a.out",
         "processId": "${command:pickProcess}"},
        {"name": "Odd", "type": "go", "request": "launch", "program": "${input:cmd}"}
    ],
    "compounds": [{"name": "All", "configurations": ["Run"]}],
    "inputs": [{"id": "who", "type": "pickString", "options": ["me", "you"]}, {"id": "cmd", "type": "command"}]}"#;
    let l = configs::parse(text, "linux");
    match resolved(&l, "Run", root, json!({})) {
        Err(Unready::Needs(n)) => assert_eq!(n[0]["id"], "who"),
        other => panic!("needs the input: {other:?}"),
    }
    let c = resolved(&l, "Run", root, json!({"who": "me"})).expect("resolved");
    assert_eq!(c["program"], "/w/src/app.py");
    assert_eq!(c["args"], json!(["me", "Release", "Release"]));
    assert_eq!(c["preLaunchTask"], "${file}", "what runs around it is left as written");
    assert!(!c.contains_key("envFile"));
    assert_eq!(c["env"], json!({"A": "own", "B": "two\nlines", "C": "kept # this", "D": "plain"}));
    match resolved(&l, "Attach", root, json!({})) {
        Err(Unready::Needs(n)) => assert_eq!(n[0]["type"], "pickProcess"),
        other => panic!("asks for the process: {other:?}"),
    }
    let a = resolved(&l, "Attach", root, json!({"command:pickProcess": "4242"})).expect("attach");
    assert_eq!(a["processId"], json!(4242));
    let odd = resolved(&l, "Odd", root, json!({}));
    assert!(matches!(odd, Err(Unready::Error(e)) if e.contains("'command', which is not read")));
    let all = resolved(&l, "All", root, json!({}));
    assert!(matches!(all, Err(Unready::Error(e)) if e.contains("is a compound")));
}

#[test]
fn configurations_are_put_in_each_adapters_words_with_notes() {
    let root = Path::new("/w");
    let t = |v: Value, trusted: bool| adapters::translate(&obj(v), root, trusted);
    let gdb = t(
        json!({"name": "C", "type": "cppdbg", "request": "launch", "program": "a.out", "MIMode": "gdb",
               "environment": [{"name": "X", "value": "1"}, {"name": "ARENA_API_KEY", "value": "fake"}],
               "stopAtEntry": true, "setupCommands": [{"text": "-enable-pretty-printing"}],
               "miDebuggerPath": "/opt/gdb", "preLaunchTask": "build"}),
        false,
    )
    .expect("gdb");
    assert_eq!((gdb.adapter, gdb.kind), ("gdb", "gdb"));
    assert_eq!(gdb.configuration["env"], json!({"X": "1"}), "the key never reaches the program");
    assert_eq!(gdb.configuration["stopAtBeginningOfMainSubprogram"], true);
    assert_eq!(gdb.configuration["cwd"], "/w");
    assert!(!gdb.configuration.contains_key("preLaunchTask"));
    assert_eq!(gdb.program, None, "miDebuggerPath only in a trusted folder");
    assert_eq!(gdb.notes.len(), 2, "{:?}", gdb.notes);
    let trusted =
        t(json!({"type": "cppdbg", "request": "launch", "MIMode": "gdb", "miDebuggerPath": "/opt/gdb"}), true);
    assert_eq!(trusted.expect("gdb").program.as_deref(), Some("/opt/gdb"));
    let remote =
        t(json!({"type": "cppdbg", "request": "launch", "MIMode": "gdb", "miDebuggerServerAddress": "h:1"}), true)
            .expect("remote");
    assert_eq!(
        (remote.configuration["request"].as_str(), remote.configuration["target"].as_str()),
        (Some("attach"), Some("h:1"))
    );
    let lldb = t(
        json!({"type": "cppdbg", "request": "launch", "MIMode": "lldb", "environment": [{"name": "X", "value": "1"}],
               "setupCommands": [{"text": "settings set x"}]}),
        true,
    )
    .expect("lldb");
    assert_eq!(lldb.adapter, "lldb-dap");
    assert_eq!(lldb.configuration["env"], json!(["X=1"]));
    assert_eq!(lldb.configuration["initCommands"], json!(["settings set x"]));
    let code = t(
        json!({"type": "lldb", "request": "launch", "program": "p", "args": "a b", "env": {"K": "v", "OPENAI_API_KEY": "fake"},
               "sourceMap": {"/b": "/s"}, "terminal": "integrated"}),
        true,
    )
    .expect("codelldb");
    assert_eq!(code.configuration["args"], json!(["a", "b"]));
    assert_eq!(code.configuration["env"], json!(["K=v"]));
    assert_eq!(code.configuration["sourceMap"], json!([["/b", "/s"]]));
    assert_eq!(code.notes, ["terminal is CodeLLDB's own: left out."]);
    let cargo = t(json!({"type": "lldb", "request": "launch", "cargo": {"args": ["build"]}}), true);
    assert!(matches!(cargo, Err(Refused::Bad(_))));
    let net = t(json!({"type": "coreclr", "request": "launch", "console": "integratedTerminal"}), true).expect("net");
    assert_eq!((net.adapter, net.kind), ("netcoredbg", "coreclr"));
    assert_eq!(net.notes.len(), 1);
    assert_eq!(t(json!({"type": "python", "request": "attach"}), true).expect("py").kind, "debugpy");
    assert_eq!(t(json!({"type": "go", "request": "launch"}), true).expect("go").adapter, "dlv");
    assert_eq!(t(json!({"type": "node", "request": "launch"}), true).expect("node").kind, "pwa-node");
    assert!(
        matches!(t(json!({"type": "chrome", "request": "launch"}), true), Err(Refused::Unsupported(w)) if w.contains("browser"))
    );
    assert!(matches!(t(json!({"type": "ruby", "request": "launch"}), true), Err(Refused::Unsupported(_))));
    assert!(matches!(t(json!({"type": "go", "request": "run"}), true), Err(Refused::Bad(_))));
}

#[test]
fn the_projects_own_configurations_are_found_and_each_one_translates() {
    let d = tempfile::tempdir().expect("temp");
    let root = d.path();
    write(
        &root.join("Cargo.toml"),
        "[package]\nname = \"tool\"\n\n[[bin]]\nname = \"one\"\npath = \"a.rs\"\n[[bin]]\nname = \"two\"\n",
    );
    write(&root.join("go.mod"), "module x\n");
    write(&root.join("main.py"), "print(1)\n");
    write(&root.join("package.json"), r#"{"scripts": {"start": "node .", "test": "x"}}"#);
    write(&root.join("web/package.json"), r#"{"scripts": {"dev": "vite"}}"#);
    write(&root.join("web/yarn.lock"), "");
    write(&root.join("CMakeLists.txt"), "project(x)\nADD_EXECUTABLE(hello main.c)\nadd_executable( hello other.c)\n");
    write(
        &root.join("app/App.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net9.0</TargetFramework></PropertyGroup></Project>",
    );
    write(&root.join("App.sln"), "");
    write(
        &root.join("tests/T.csproj"),
        "<Project><OutputType>Exe</OutputType><PackageReference Include=\"Microsoft.NET.Test.Sdk\"/></Project>",
    );
    let l = configs::load(root, "Release");
    let names: Vec<&str> = l.configs.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            ".NET: App",
            "npm: start",
            "npm: dev - web",
            "Python: Current File",
            "Go: Run Package",
            "Cargo: Run one",
            "Cargo: Run two",
            "CMake: hello"
        ]
    );
    let find = |n: &str| &l.find(n).expect(n).configuration;
    assert_eq!(
        find(".NET: App")["program"],
        "${workspaceFolder}/app/bin/${codeArena.buildConfiguration}/net9.0/App.dll"
    );
    assert_eq!(find(".NET: App")["preLaunchTask"], "dotnet: build");
    assert_eq!(find("npm: dev - web")["runtimeExecutable"], "yarn");
    assert_eq!(find("Cargo: Run two")["program"], "${workspaceFolder}/target/release/two");
    assert_eq!(find("Cargo: Run two")["preLaunchTask"], "cargo: build");
    assert_eq!(find("Python: Current File")["pythonArgs"], json!(["-O"]));
    assert!(l.errors.is_empty(), "every task a configuration names is one of the folder's: {:?}", l.errors);
    for c in &l.configs {
        assert!(adapters::translate(&c.configuration, root, true).is_ok(), "{} translates", c.name);
    }
    let listed = listed(&l, root, true);
    assert_eq!(listed["configurations"][0]["source"], "detected");
    assert_eq!(listed["configurations"][0]["adapter"], "netcoredbg");
    assert!(listed["configurations"][0]["configuration"].is_object());
}

#[test]
fn launch_json_wins_over_a_detected_name_and_a_missing_task_is_said() {
    let d = tempfile::tempdir().expect("temp");
    let root = d.path();
    write(&root.join("go.mod"), "module x\n");
    write(
        &root.join(".vscode/launch.json"),
        r#"{"configurations": [{"name": "Go: Run Package", "type": "go", "request": "launch", "preLaunchTask": "nope"},
            {"name": "Built", "type": "go", "request": "launch", "preLaunchTask": "${defaultBuildTask}"}]}"#,
    );
    let l = configs::load(root, "Debug");
    assert_eq!(l.configs.len(), 2);
    assert_eq!(l.configs[0].source, configs::LAUNCH);
    assert_eq!(l.errors.len(), 1, "{:?}", l.errors);
    assert!(l.errors[0].contains("its preLaunchTask 'nope' is no task"), "{:?}", l.errors);
}

#[test]
fn small_files_are_read_as_their_tools_write_them() {
    assert_eq!(configs::cargo_bins("[workspace]\nmembers = [\"a\"]\n", Path::new("/none")), Vec::<String>::new());
    assert_eq!(configs::cmake_executables("add_executable(a b)\nadd_library(c d)\n"), ["a"]);
    assert_eq!(configs::env_file("A=1\nA=2\n=x\n"), [("A".to_string(), "2".to_string())]);
}

#[test]
fn an_adapters_setting_entry_is_a_command_a_port_or_wrong() {
    assert_eq!(
        Own::of(&json!({"command": ["gdb", "-i", "dap"]})),
        Own::Command(vec!["gdb".into(), "-i".into(), "dap".into()])
    );
    assert_eq!(Own::of(&json!({"port": 4711})), Own::Port(4711));
    assert!(matches!(Own::of(&json!({"command": []})), Own::Wrong(_)));
    assert!(matches!(Own::of(&json!({"port": 70000})), Own::Wrong(_)));
}

#[test]
fn a_check_says_the_version_or_why_it_will_not_do() {
    let p = Path::new("/usr/bin/gdb");
    assert_eq!(adapters::judge("gdb", p, Ok("GNU gdb (GDB) 15.1\n".into())), Ok(Some("15.1".into())));
    assert!(adapters::judge("gdb", p, Ok("GNU gdb (GDB) 12.1\n".into())).is_err_and(|e| e.contains("gdb 14 or later")));
    assert!(adapters::judge("debugpy", p, Err("exit 1".into())).is_err_and(|e| e.contains("not installed")));
    assert!(adapters::judge("js-debug", p, Ok("v16.2.0".into())).is_err());
    assert_eq!(adapters::judge("js-debug", p, Ok("v20.11.1".into())), Ok(Some("20.11.1".into())));
}

#[cfg(unix)]
#[test]
fn an_adapter_is_found_in_the_setting_then_the_data_folder_then_path_never_in_the_folder() {
    let d = tempfile::tempdir().expect("temp");
    let (root, data, bin, home) =
        (d.path().join("w"), d.path().join("data"), d.path().join("bin"), d.path().join("home"));
    std::fs::create_dir_all(&root).expect("root");
    program(&bin.join("gdb"), "#!/bin/sh\necho 'GNU gdb (GDB) 15.2'\n");
    program(&bin.join("lldb-dap-17"), "#!/bin/sh\necho 'lldb version 17.0.6'\n");
    program(&bin.join("lldb-dap-18"), "#!/bin/sh\necho 'lldb version 18.1.3'\n");
    program(&data.join("adapters/netcoredbg/current/netcoredbg"), "#!/bin/sh\necho 'NET Core debugger 3.1.0'\n");
    program(&home.join("go/bin/dlv"), "#!/bin/sh\necho 'Version: 1.23.0'\n");
    program(&root.join("bin/dlv"), "#!/bin/sh\necho no\n");
    let env = vec![(OsString::from("PATH"), std::env::join_paths([&bin, &root.join("bin")]).expect("path"))];
    let look = Look { root: &root, data: &data, home: Some(&home), env: &env, trusted: false };
    let v = Versions::default();
    let gdb = adapters::find("gdb", None, &look, &v).expect("gdb");
    assert_eq!(
        (gdb.version.as_deref(), gdb.args.clone()),
        (Some("15.2"), vec!["-q".to_string(), "-i".into(), "dap".into()])
    );
    let lldb = adapters::find("lldb-dap", None, &look, &v).expect("lldb");
    assert_eq!(lldb.program, bin.join("lldb-dap-18"), "the newest first");
    let net = adapters::find("netcoredbg", None, &look, &v).expect("netcoredbg");
    assert_eq!(net.version.as_deref(), Some("3.1.0"));
    let dlv = adapters::find("dlv", None, &look, &v).expect("dlv");
    assert_eq!(dlv.program, home.join("go/bin/dlv"), "not the folder's own dlv on PATH");
    assert!(dlv.listens());
    let own = adapters::find("gdb", Some(&json!({"port": 4711})), &look, &v).expect("own");
    assert_eq!((own.port, own.path.as_str()), (Some(4711), "127.0.0.1:4711"));
    let gone = adapters::find("gdb", Some(&json!({"command": ["/no/gdb"]})), &look, &v);
    assert!(gone.is_err_and(|e| e.contains("is not there")));
    let none = adapters::find("js-debug", None, &look, &v);
    assert!(none.is_err_and(|e| e.contains("is not here")));
    let all = adapters::list(&json!({}), &look, &v);
    assert_eq!(all.len(), adapters::CATALOG.len());
    let js = all.iter().find(|a| a["id"] == "js-debug").expect("js-debug");
    assert_eq!(js["found"], false);
    assert!(js["install"].as_str().is_some_and(|i| i.contains("js-debug-dap")));
    let c = Candidate { program: bin.join("gdb"), args: Vec::new(), env: Vec::new() };
    assert_eq!(v.of("gdb", &c, &look), Ok(Some("15.2".into())), "asked once, kept");
    program(&root.join(".venv/bin/python"), "#!/bin/sh\necho 1.8.2\n");
    assert!(adapters::find("debugpy", None, &look, &v).is_err(), "the folder's Python runs only once it is trusted");
    let trusted = Look { trusted: true, ..look };
    let py = adapters::find("debugpy", None, &trusted, &v).expect("debugpy");
    assert_eq!((py.program, py.version.as_deref()), (root.join(".venv/bin/python"), Some("1.8.2")));
}

#[test]
fn processes_are_read_from_proc_and_offered_as_picks() {
    let d = tempfile::tempdir().expect("temp");
    let p = d.path();
    write(&p.join("10/cmdline"), "node\0server.js\0--port\x00300\0");
    write(&p.join("10/comm"), "node\n");
    write(&p.join("11/cmdline"), "");
    write(&p.join("11/comm"), "kthreadd\n");
    write(&p.join("12/cmdline"), &format!("/usr/bin/long\0{}", "x".repeat(400)));
    write(&p.join("self/cmdline"), "self\0");
    let items = from_proc(p);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["pid"], 12);
    assert_eq!(items[0]["name"], "long");
    assert!(items[0]["command"].as_str().is_some_and(|c| c.chars().count() == 301 && c.ends_with('…')));
    assert_eq!(items[1], json!({"pid": 10, "name": "node", "command": "node server.js --port 300"}));
    let picks = pick_options(&items[1..]);
    assert_eq!(picks[0], json!({"label": "node", "value": "10", "description": "10  node server.js --port 300"}));
}

#[test]
fn a_debuggee_has_the_person_s_environment_without_the_keys_code_arena_reads() {
    let env = [("PATH", "/usr/bin"), ("ARENA_API_KEY", "fake-key"), ("OPENAI_API_KEY", "fake"), ("HOME", "/h")];
    let got = debuggee_env_of(env.iter().map(|(k, v)| ((*k).into(), (*v).into())));
    let names: Vec<_> = got.iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["PATH", "HOME"]);
}

#[test]
fn a_debug_sessions_job_says_how_it_ended() {
    use ca_core::job::State;
    let at = |v: Value| {
        let j = session_job("3", &v, "/w");
        (j.id, j.title, j.state, j.result)
    };
    assert_eq!(
        at(json!({"name": "app", "state": "running"})),
        ("debug:session:3".into(), "app".into(), State::Running, None)
    );
    assert_eq!(at(json!({"name": "app", "state": "ended", "exit_code": 0})).2, State::Completed);
    assert_eq!(at(json!({"name": "app", "state": "ended", "exit_code": 2})).3, Some("exit code 2".into()));
    let failed = at(json!({"name": "app", "state": "ended", "error": "the adapter ended"}));
    assert_eq!((failed.2, failed.3), (State::Failed, Some("the adapter ended".into())));
}
