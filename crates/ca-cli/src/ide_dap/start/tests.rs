use super::*;

const LAUNCH: &str = r#"{
    "version": "0.2.0",
    "configurations": [
        {"name": "Py", "type": "debugpy", "request": "launch", "program": "${workspaceFolder}/a.py", "preLaunchTask": "build"},
        {"name": "Asks", "type": "debugpy", "request": "launch", "program": "${input:file}"},
        {"name": "Server", "type": "debugpy", "request": "attach", "debugServer": 4711},
        {"name": "Go", "type": "go", "request": "launch", "program": "."}
    ],
    "compounds": [{"name": "Both", "configurations": ["Py", "Server"], "preLaunchTask": "serve", "stopAll": true}],
    "inputs": [{"id": "file", "type": "promptString", "description": "Which file?"}]
}"#;

fn planned(name: &str, inputs: Value, running: usize) -> Result<Plan, Refusal> {
    let d = tempfile::tempdir().expect("ok");
    std::fs::create_dir_all(d.path().join(".vscode")).expect("ok");
    std::fs::write(d.path().join(".vscode/launch.json"), LAUNCH).expect("ok");
    let launch = configs::load(d.path(), "Debug");
    let inputs = inputs.as_object().cloned().unwrap_or_default();
    let env = |_: &str| None;
    let config = |_: &str| None;
    let cx = ide_vars::Ctx {
        folder: d.path(),
        file: None,
        line: None,
        selected: "",
        build: "Debug",
        inputs: &inputs,
        env: &env,
        config: &config,
    };
    let found = |id: &str| match id {
        "debugpy" => Ok(Found {
            id: "debugpy",
            program: "/usr/bin/python3".into(),
            args: vec!["-m".into(), "debugpy.adapter".into()],
            env: Vec::new(),
            port: None,
            path: "/usr/bin/python3".into(),
            version: None,
        }),
        other => Err((format!("{other} is not installed."), format!("Install {other}."))),
    };
    // As the tasks' own: an input answered is not asked again.
    let task_needs = |label: &str| {
        let asks = label == "serve" && !inputs.contains_key("port");
        Ok(if asks { vec![json!({"id": "port", "type": "promptString"})] } else { vec![] })
    };
    plan_of(&launch, name, &cx, d.path(), running, &found, &task_needs)
}

#[test]
fn a_configuration_is_planned_with_its_adapter_and_its_task() {
    let p = planned("Py", json!({}), 0).expect("ok");
    assert_eq!(p.members.len(), 1);
    let m = &p.members[0];
    assert_eq!((m.adapter, m.pre_launch_task.as_deref()), ("debugpy", Some("build")));
    assert!(m.found.is_some() && m.server.is_none());
    assert!(m.configuration.get("preLaunchTask").is_none());
    assert!(m.configuration["program"].as_str().unwrap_or("").ends_with("/a.py"));
}

#[test]
fn what_is_not_there_is_refused_with_why() {
    let Refusal(kind, v) = planned("Nothing", json!({}), 0).err().expect("refused");
    assert_eq!((kind, v["kind"].as_str()), ("debug_failed", Some("bad")));
    let Refusal(kind, v) = planned("Go", json!({}), 0).err().expect("refused");
    assert_eq!(
        (kind, v["kind"].as_str(), v["install"].as_str()),
        ("debug_failed", Some("no_adapter"), Some("Install dlv."))
    );
    let Refusal(_, v) = planned("Py", json!({}), session::MOST).err().expect("refused");
    assert_eq!(v["kind"], "too_many");
}

#[test]
fn the_inputs_are_asked_before_anything_starts() {
    let Refusal(kind, v) = planned("Asks", json!({}), 0).err().expect("refused");
    assert_eq!(kind, "debug_needs");
    assert_eq!(v["inputs"][0]["id"], "file");
    let p = planned("Asks", json!({"file": "b.py"}), 0).expect("ok");
    assert_eq!(p.members[0].configuration["program"], "b.py");
}

#[test]
fn a_compound_starts_each_of_its_configurations_after_its_task() {
    let Refusal(kind, v) = planned("Both", json!({}), 0).err().expect("refused");
    assert_eq!((kind, v["inputs"][0]["id"].as_str()), ("debug_needs", Some("port")));
    let p = planned("Both", json!({"port": "1"}), 0).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((p.compound.as_deref(), p.stop_all, p.task.as_deref()), (Some("Both"), true, Some("serve")));
    let names: Vec<&str> = p.members.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["Py", "Server"]);
    // debugServer: the adapter already listens there, none is started.
    assert_eq!((p.members[1].server, p.members[1].found.is_none()), (Some(4711), true));
    assert!(planned("Both", json!({"port": "1"}), session::MOST - 1).is_err());
}
