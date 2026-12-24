//! Benchmark mode, as the real binary runs it against a fake gateway: off, a run is the run it always was (no seed, no
//! temperature, memory tools offered, no `benchmark` in its result); on (the flag or the environment), the memory tools
//! are not offered, the seed and temperature are sent, and the result records the mode. And the session such a run
//! leaves is found by `export --trajectory` from the same folder.

use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in [
        "ARENA_URL",
        "ARENA_API_KEY",
        "ARENA_GATEWAY_URL",
        "ARENA_MCP_URL",
        "ARENA_MODEL",
        "CODE_ARENA_MODE",
        "CODE_ARENA_BENCHMARK",
        "CODE_ARENA_SEED",
        "CODE_ARENA_TEMPERATURE",
    ] {
        c.env_remove(v);
    }
    c
}

fn signed_in(c: &mut Command, gateway: &str) {
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
}

/// Answers every request with "done" and keeps the bodies it was sent.
struct Records(Arc<Mutex<Vec<Value>>>);

impl Respond for Records {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        self.0.lock().expect("lock").push(serde_json::from_slice(&r.body).expect("json body"));
        let ev = json!({"choices": [{"delta": {"content": "done"}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
    }
}

async fn gateway() -> (MockServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Records(seen.clone())).mount(&g).await;
    (g, seen)
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

/// One `-p` run in `folder`; its result object.
fn run(
    home: &std::path::Path,
    folder: &std::path::Path,
    g: &MockServer,
    extra: &[&str],
    env: &[(&str, &str)],
) -> Value {
    let mut c = code_arena(home);
    c.args(["-p", "hi", "--output", "json"]).args(extra).arg("-C").arg(folder);
    for (k, v) in env {
        c.env(k, v);
    }
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("json")
}

#[tokio::test]
async fn off_a_run_sends_no_seed_or_temperature_offers_memory_and_records_no_mode_even_with_them_in_the_environment() {
    let (g, seen) = gateway().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let v = run(home.path(), folder.path(), &g, &[], &[("CODE_ARENA_SEED", "7"), ("CODE_ARENA_TEMPERATURE", "0.1")]);
    assert!(v.get("benchmark").is_none(), "{v}");
    let first = seen.lock().expect("lock")[0].clone();
    assert!(first.get("seed").is_none() && first.get("temperature").is_none(), "{first}");
    let names = tool_names(&first);
    assert!(names.contains(&"remember".to_string()), "memory is offered by default: {names:?}");
}

#[tokio::test]
async fn the_flag_and_the_environment_both_turn_it_on() {
    for (extra, env) in [(vec!["--benchmark"], vec![]), (vec![], vec![("CODE_ARENA_BENCHMARK", "1")])] {
        let (g, seen) = gateway().await;
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        let mut env = env;
        env.extend([("CODE_ARENA_SEED", "7"), ("CODE_ARENA_TEMPERATURE", "0")]);
        let v = run(home.path(), folder.path(), &g, &extra, &env);
        assert_eq!(v["benchmark"]["mode"], "benchmark", "{v}");
        assert_eq!(
            (v["benchmark"]["seed_requested"].as_i64(), v["benchmark"]["temperature_requested"].as_f64()),
            (Some(7), Some(0.0)),
            "{v}"
        );
        assert_eq!(v["benchmark"]["sandbox_setting"], "auto", "{v}");
        let first = seen.lock().expect("lock")[0].clone();
        assert_eq!((first["seed"].as_i64(), first["temperature"].as_f64()), (Some(7), Some(0.0)), "{first}");
        let names = tool_names(&first);
        for gone in ["remember", "remember_project", "web_fetch", "web_search"] {
            assert!(!names.contains(&gone.to_string()), "{gone} offered in benchmark mode: {names:?}");
        }
        assert!(names.contains(&"read_file".to_string()), "{names:?}");
    }
}

#[tokio::test]
async fn export_finds_the_session_a_run_left_in_the_same_folder_and_by_its_id() {
    let (g, _) = gateway().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let v = run(home.path(), folder.path(), &g, &["--benchmark"], &[]);
    let id = v["session"].as_str().expect("a session id").to_string();
    for extra in [vec![], vec!["--session", id.as_str()]] {
        let mut c = code_arena(home.path());
        // -C goes before the subcommand: what follows `export` is its own words.
        c.arg("-C").arg(folder.path()).args(["export", "--trajectory"]).args(&extra);
        signed_in(&mut c, &g.uri());
        let out = c.output().expect("runs");
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).expect("a json line"))
            .collect();
        assert_eq!((lines[0]["type"].as_str(), lines[0]["session"].as_str()), (Some("session"), Some(id.as_str())));
        let roles: Vec<&str> = lines[1..].iter().filter_map(|l| l["role"].as_str()).collect();
        assert_eq!(roles, ["user", "assistant"], "{lines:?}");
        assert_eq!(lines[2]["content"], "done");
    }
}

/// Answers with one call after another, then with words.
struct Calls(Vec<(&'static str, Value)>, std::sync::atomic::AtomicUsize);

impl Respond for Calls {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let n = self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let ev = match self.0.get(n) {
            Some((name, args)) => json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1",
                "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]}),
            None => json!({"choices": [{"delta": {"content": "done"}, "finish_reason": "stop"}]}),
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
    }
}

/// A notebook's cell changed by a run, and the page of where that run's time went.
#[tokio::test]
async fn a_run_changes_a_notebooks_cell_and_its_trace_has_the_calls_own_times() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let cell = r#"{"cell_type":"code","execution_count":3,"id":"aa","metadata":{},"outputs":[],"source":["x = 1"]}"#;
    let book = format!(r#"{{"cells":[{cell}],"metadata":{{"n":NaN}},"nbformat":4,"nbformat_minor":5}}"#);
    std::fs::write(folder.path().join("a.ipynb"), &book).expect("notebook");
    let g = MockServer::start().await;
    let calls = vec![
        ("load_tools", json!({"names": ["notebook_edit"]})),
        ("read_file", json!({"path": "a.ipynb"})),
        ("notebook_edit", json!({"path": "a.ipynb", "action": "replace", "cell": "aa", "source": "x = 2"})),
        ("read_file", json!({"path": "none.txt"})),
    ];
    Mock::given(path("/v1/chat/completions")).respond_with(Calls(calls, Default::default())).mount(&g).await;
    run(home.path(), folder.path(), &g, &["--mode", "yolo"], &[]);
    let now = std::fs::read_to_string(folder.path().join("a.ipynb")).expect("read");
    assert_eq!(now, book.replace("x = 1", "x = 2").replace("\"execution_count\":3", "\"execution_count\":null"));

    let page = folder.path().join("t.html");
    let trace = |more: &[&str]| {
        let mut c = code_arena(home.path());
        c.arg("-C").arg(folder.path()).arg("trace").arg("--out").arg(&page).args(more);
        signed_in(&mut c, &g.uri());
        c.output().expect("runs")
    };
    let out = trace(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let t = std::fs::read_to_string(&page).expect("the page");
    assert!(t.contains("<b>notebook_edit</b> a.ipynb"), "{t}");
    assert!(t.contains("<b>load_tools</b>"), "{t}");
    assert!(!t.contains("\"took\">about ") && !t.contains("\"About\""), "each call's own time was kept: {t}");
    assert_eq!(t.matches("<strong>failed</strong>").count(), 1, "{t}");
    assert_ne!(trace(&[]).status.code(), Some(0), "a file that is there is left");
    assert_eq!(trace(&["--force"]).status.code(), Some(0));
}

/// The first request's whole body, for a run whose person keeps one memory line on this machine.
async fn first_request_with_a_memory_line(extra: &[&str]) -> String {
    let (g, seen) = gateway().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    std::fs::write(home.path().join("config/memory.md"), "- The zebrafinch protocol listens on quokka port 4242\n")
        .expect("memory");
    let mut c = code_arena(home.path());
    c.args(["-p", "tell me about the zebrafinch protocol", "--output", "json"])
        .args(extra)
        .arg("-C")
        .arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let first = seen.lock().expect("lock")[0].clone();
    first["messages"].to_string()
}

#[tokio::test]
async fn off_a_run_recalls_this_machines_memory_into_the_prompt_and_on_it_does_not() {
    let off = first_request_with_a_memory_line(&[]).await;
    assert!(off.contains("quokka"), "memory is recalled by default: {off}");
    let on = first_request_with_a_memory_line(&["--benchmark"]).await;
    assert!(!on.contains("quokka"), "benchmark mode put a memory file in the prompt: {on}");
}
