//! The outside tools themselves (language servers, debuggers, package managers, a mutation tool), used by the program as
//! it is built, with a stand-in for the model alone. Everywhere else they are stand-ins too.
//!
//! A tool that is not on this machine is said (`skipped: no gopls here`) and its test passes, unless
//! `REAL_TOOLS_REQUIRED` names its group (`servers`, `debuggers`, `packages`; with commas for more): there it fails, so
//! that a run which was to show something never passes by showing nothing. The group `packages` asks the registries on
//! the network, so it runs only where it is named. What a tool said is printed (`--nocapture`), to make fixtures from.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// How long a server that still indexes is asked again.
const INDEXES: Duration = Duration::from_secs(120);

/// What becomes of a test whose tool may be missing.
#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Runs,
    Skips(String),
    Fails(String),
}

/// `required` is `REAL_TOOLS_REQUIRED`'s value; `works` says whether a tool is there and starts.
fn gate(group: &str, tools: &[&str], required: &str, works: &dyn Fn(&str) -> bool) -> Gate {
    let named = required.split(',').any(|g| g.trim() == group);
    match tools.iter().find(|t| !works(t)) {
        Some(t) if named => Gate::Fails(format!("no {t} here, and REAL_TOOLS_REQUIRED names {group}")),
        Some(t) => Gate::Skips(format!("skipped: no {t} here")),
        None if group == "packages" && !named => {
            Gate::Skips("skipped: it asks the network; REAL_TOOLS_REQUIRED=packages runs it".into())
        }
        None => Gate::Runs,
    }
}

/// Whether the program is in one of `paths` and says something about itself: the name alone may be a stub's (rustup puts
/// a `rust-analyzer` on PATH that only says that the component is not installed).
fn works_in(paths: &std::ffi::OsStr, tool: &str) -> bool {
    let ask = |program: &str, args: &[&str]| {
        let at = std::env::split_paths(paths).map(|d| d.join(program)).find(|p| p.is_file())?;
        let o = Command::new(at).args(args).stdin(std::process::Stdio::null()).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    match tool {
        "debugpy" => ask("python3", &["-c", "import debugpy"]).is_some(),
        // Its adapter came with 14.
        "gdb" => ask("gdb", &["--version"]).is_some_and(|v| {
            let version = v.lines().next().unwrap_or_default().rsplit(' ').next().unwrap_or_default();
            version.split('.').next().and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 14)
        }),
        "gopls" => ask("gopls", &["version"]).is_some(),
        "cargo-mutants" => ask("cargo-mutants", &["mutants", "--version"]).is_some(),
        // A server that says no version of its own: the checker beside it does.
        "pyright" => {
            ask("pyright", &["--version"]).is_some()
                && std::env::split_paths(paths).any(|d| d.join("pyright-langserver").is_file())
        }
        _ => ask(tool, &["--version"]).is_some(),
    }
}

/// Whether the test goes on.
fn there(group: &str, tools: &[&str]) -> bool {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let required = std::env::var("REAL_TOOLS_REQUIRED").unwrap_or_default();
    match gate(group, tools, &required, &|t| works_in(&paths, t)) {
        Gate::Runs => true,
        Gate::Skips(why) => {
            println!("{why}");
            false
        }
        Gate::Fails(why) => panic!("{why}"),
    }
}

/// One call the model makes. While its result does not have `until` in it, `back` is called, a while waited, and it is
/// made again.
struct Step {
    tool: &'static str,
    args: Value,
    until: &'static str,
    back: Option<(&'static str, Value)>,
}

#[derive(Default)]
struct Seen {
    /// The tools' results, in order, and what the debugger's helper was given.
    said: Vec<String>,
    helper: Vec<String>,
}

struct State {
    at: usize,
    since: Instant,
    pauses: usize,
    /// What was called last: the step, its `back`, or the wait.
    last: u8,
}

struct Model {
    steps: Vec<Step>,
    state: Mutex<State>,
    seen: Arc<Mutex<Seen>>,
}

fn answers(event: Value) -> ResponseTemplate {
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 10}});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n"))
}

fn says(text: &str) -> ResponseTemplate {
    answers(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

fn calls(id: usize, tool: &str, args: &Value) -> ResponseTemplate {
    answers(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{id}"),
        "function": {"name": tool, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]}))
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let last = messages.iter().rev().find(|m| m["role"] != "system").cloned().unwrap_or_default();
        let text = last["content"].as_str().map_or_else(|| last["content"].to_string(), str::to_string);
        let mut seen = self.seen.lock().expect("seen");
        let named = |t: &Value| t["function"]["name"] == "debugger";
        if body["tools"].as_array().is_some_and(|t| t.iter().any(named)) {
            seen.helper.push(text);
            return if last["role"] == "tool" {
                says("The sum is wrong at that line.")
            } else {
                calls(messages.len(), "debugger", &json!({"action": "eval", "expression": "a + b"}))
            };
        }
        let mut s = self.state.lock().expect("state");
        if last["role"] == "tool" {
            seen.said.push(text.clone());
            let Some(step) = self.steps.get(s.at) else { return says("Done.") };
            match s.last {
                0 if text.contains(step.until) => {
                    *s = State { at: s.at + 1, since: Instant::now(), pauses: 0, last: 0 };
                }
                0 if s.since.elapsed() > INDEXES => return says("It never said it."),
                0 if step.back.is_some() => s.last = 1,
                0 | 1 => s.last = 2,
                _ => s.last = 0,
            }
        }
        let Some(step) = self.steps.get(s.at) else { return says("Done.") };
        match (s.last, &step.back) {
            (1, Some((tool, args))) => calls(messages.len(), tool, args),
            (2, _) => {
                s.pauses += 1;
                let wait = json!({"command": format!("sleep 3; echo wait {}", s.pauses)});
                calls(messages.len(), "run_shell", &wait)
            }
            _ => calls(messages.len(), step.tool, &step.args),
        }
    }
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
}

impl Place {
    /// A trusted folder with these files, committed, and a home of its own.
    fn new(files: &[(&str, &str)]) -> Place {
        let p = Place { home: tempfile::tempdir().expect("home"), folder: tempfile::tempdir().expect("folder") };
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "memory.autoCapture": false,
            "browser.enabled": false, "tools.languageServers": "auto", "tools.debugger": true});
        write(p.home.path(), &[("config/settings.json", settings.to_string().as_str())]);
        write(p.folder.path(), files);
        p.git(&["init", "-q", "-b", "main"]);
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
            p.git(&["config", k, v]);
        }
        p.git(&["add", "."]);
        p.git(&["commit", "-qm", "start"]);
        let trusted = p.program().arg("trust").arg(p.root()).arg("--yes").output().expect("runs");
        assert!(trusted.status.success(), "{}", String::from_utf8_lossy(&trusted.stderr));
        p
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.folder.path()).expect("real")
    }

    fn git(&self, args: &[&str]) {
        let o = Command::new("git").args(args).current_dir(self.folder.path()).output().expect("git");
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.folder.path().join(name)).expect("read")
    }

    fn program(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        for v in ["ARENA_MCP_URL", "ARENA_URL", "ARENA_API_KEY", "CODE_ARENA_MODE", "CARGO_TARGET_DIR"] {
            c.env_remove(v);
        }
        // The toolchains stay where they are: a home of its own has none.
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for (var, folder) in [("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")] {
                if std::env::var_os(var).is_none() && home.join(folder).is_dir() {
                    c.env(var, home.join(folder));
                }
            }
        }
        c.env("CODE_ARENA_HOME", self.home.path())
            .env("HOME", self.home.path())
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .stdin(std::process::Stdio::null())
            .current_dir(self.folder.path());
        c
    }

    /// One `-p` run in which the model makes these calls, and what the tools said.
    async fn run(&self, steps: Vec<Step>) -> Seen {
        let gateway = MockServer::start().await;
        let seen = Arc::new(Mutex::new(Seen::default()));
        let state = Mutex::new(State { at: 0, since: Instant::now(), pauses: 0, last: 0 });
        Mock::given(path("/v1/chat/completions"))
            .respond_with(Model { steps, state, seen: seen.clone() })
            .mount(&gateway)
            .await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&gateway)
            .await;
        let mut c = self.program();
        c.args(["-p", "go", "--mode", "yolo", "-C"])
            .arg(self.folder.path())
            .env("ARENA_URL", "http://127.0.0.1:9")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", gateway.uri())
            .env("ARENA_MODEL", "qwen");
        let out = tokio::task::spawn_blocking(move || c.output().expect("runs")).await.expect("ran");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let seen = std::mem::take(&mut *seen.lock().expect("seen"));
        for (n, said) in seen.said.iter().enumerate() {
            println!("== result {}\n{said}", n + 1);
        }
        for said in &seen.helper {
            println!("== to the debugger's helper\n{said}");
        }
        seen
    }
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let at = root.join(name);
        std::fs::create_dir_all(at.parent().expect("parent")).expect("mkdir");
        std::fs::write(at, text).expect("write");
    }
}

/// A small project of one language: `area` in one file, called in another.
struct Project {
    files: &'static [(&'static str, &'static str)],
    /// The file that declares it, and the one that calls it.
    declares: &'static str,
    calls: &'static str,
    /// The declaration, and as it breaks the caller.
    was: &'static str,
    breaks: &'static str,
    /// A file moved, and the line that then names it, where the server mends imports.
    moved: Option<(&'static str, &'static str, &'static str)>,
    /// The server's name as the program says it.
    server: &'static str,
}

/// An edit that breaks a caller elsewhere is told as a new error there; a rename changes both files and names the
/// server; a file moved takes its imports along.
async fn a_server_is_used(p: Project) {
    let place = Place::new(p.files);
    let edit = |old: &str, new: &str| json!({"path": p.declares, "old_string": old, "new_string": new});
    let seen = place
        .run(vec![
            Step {
                tool: "code_nav",
                args: json!({"action": "references", "symbol": "area", "path": p.declares}),
                until: p.calls,
                back: None,
            },
            Step {
                tool: "edit_file",
                args: edit(p.was, p.breaks),
                until: "New errors in files that use what changed",
                back: Some(("edit_file", edit(p.breaks, p.was))),
            },
        ])
        .await;
    let last = seen.said.last().cloned().unwrap_or_default();
    let (_, elsewhere) = last.split_once("New errors in files that use what changed:").expect("the caller's error");
    assert!(elsewhere.contains(&format!("{}:", p.calls)), "{last}");

    let place = Place::new(p.files);
    let by = format!("Renamed area to surface ({}", p.server);
    let rename = json!({"action": "rename", "symbol": "area", "path": p.declares, "to": "surface"});
    let mut steps = vec![Step {
        tool: "code_nav",
        args: json!({"action": "references", "symbol": "area", "path": p.declares}),
        until: p.server,
        back: None,
    }];
    steps.push(Step { tool: "code_change", args: rename, until: "Renamed area to surface (", back: None });
    if let Some((from, to, _)) = p.moved {
        let args = json!({"action": "rename_file", "path": from, "to": to});
        steps.push(Step { tool: "code_change", args, until: "Moved ", back: None });
    }
    let seen = place.run(steps).await;
    let renamed = seen.said.iter().find(|s| s.contains("Renamed area")).cloned().unwrap_or_default();
    assert!(renamed.contains(&by), "the server did it, not the names alone: {renamed}");
    let calls = place.read(p.calls);
    assert!(calls.contains("surface") && !calls.contains("area"), "{calls}");
    let (declares, line) = match p.moved {
        Some((from, to, line)) => {
            assert!(!place.root().join(from).exists());
            (if from == p.declares { to } else { p.declares }, line)
        }
        None => (p.declares, ""),
    };
    let declares = place.read(declares);
    assert!(declares.contains("surface") && !declares.contains("area"), "{declares}");
    assert!(calls.contains(line), "the import follows the file: {calls}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_analyzer() {
    if !there("servers", &["rust-analyzer", "cargo"]) {
        return;
    }
    a_server_is_used(Project {
        files: &[
            ("Cargo.toml", "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n"),
            (".gitignore", "target\n"),
            ("src/lib.rs", "pub mod square;\npub mod floor;\n"),
            ("src/square.rs", "pub fn area(side: u32) -> u32 {\n    side * side\n}\n"),
            ("src/floor.rs", "pub fn price(side: u32) -> u32 {\n    3 * crate::square::area(side)\n}\n"),
        ],
        declares: "src/square.rs",
        calls: "src/floor.rs",
        was: "pub fn area(side: u32) -> u32 {",
        breaks: "pub fn area(side: u32, _by: u32) -> u32 {",
        moved: Some(("src/square.rs", "src/box4.rs", "crate::box4::")),
        server: "rust-analyzer",
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn gopls() {
    if !there("servers", &["gopls", "go"]) {
        return;
    }
    a_server_is_used(Project {
        files: &[
            ("go.mod", "module example.test/shapes\n\ngo 1.21\n"),
            ("square.go", "package shapes\n\nfunc area(side int) int {\n\treturn side * side\n}\n"),
            ("floor.go", "package shapes\n\nfunc Price(side int) int {\n\treturn 3 * area(side)\n}\n"),
        ],
        declares: "square.go",
        calls: "floor.go",
        was: "func area(side int) int {",
        breaks: "func area(side int, by int) int {",
        // A file's name is no part of a Go import.
        moved: None,
        server: "gopls",
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn typescript_language_server() {
    if !there("servers", &["typescript-language-server"]) {
        return;
    }
    a_server_is_used(Project {
        files: &[
            (
                "tsconfig.json",
                "{\"compilerOptions\": {\"strict\": true, \"module\": \"esnext\"}, \"include\": [\"*.ts\"]}\n",
            ),
            ("square.ts", "export function area(side: number): number {\n  return side * side;\n}\n"),
            (
                "floor.ts",
                "import { area } from \"./square\";\n\nexport const price = (side: number) => 3 * area(side);\n",
            ),
        ],
        declares: "square.ts",
        calls: "floor.ts",
        was: "area(side: number): number {",
        breaks: "area(side: number, by: number): number {",
        moved: Some(("square.ts", "box4.ts", "from \"./box4\"")),
        server: "typescript-language-server",
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pyright() {
    if !there("servers", &["pyright"]) {
        return;
    }
    a_server_is_used(Project {
        files: &[
            ("pyrightconfig.json", "{\"include\": [\".\"]}\n"),
            ("square.py", "def area(side: int) -> int:\n    return side * side\n"),
            ("floor.py", "from square import area\n\n\ndef price(side: int) -> int:\n    return 3 * area(side)\n"),
        ],
        declares: "square.py",
        calls: "floor.py",
        was: "def area(side: int) -> int:",
        breaks: "def area(side: int, by: int) -> int:",
        moved: Some(("square.py", "box4.py", "from box4 import")),
        server: "Pyright",
    })
    .await;
}

/// `debug_test` on this command: its helper is shown the values at the line.
async fn a_debugger_is_used(place: &Place, command: &str, line: &str) {
    let args = json!({"test_command": command, "stop_at": [line], "show": ["total"], "question": "Why is total 7?"});
    let seen = place.run(vec![Step { tool: "debug_test", args, until: "", back: None }]).await;
    let first = seen.helper.first().cloned().unwrap_or_default();
    assert!(first.contains(&format!("at {line}")) && first.contains("total = 7"), "{first}\n{:?}", seen.said);
    assert!(seen.helper.get(1).is_some_and(|s| s.contains('7')), "a + b: {:?}", seen.helper);
    assert!(seen.said.iter().any(|s| s.contains("The sum is wrong at that line.")), "{:?}", seen.said);
}

#[tokio::test(flavor = "multi_thread")]
async fn gdb() {
    if !there("debuggers", &["gdb", "cc"]) {
        return;
    }
    let source =
        "int add(int a, int b) {\n  int total = a + b;\n  return total;\n}\nint main(void) {\n  return add(3, 4);\n}\n";
    let place = Place::new(&[("sum.c", source)]);
    let built = Command::new("cc").args(["-g", "-O0", "-o", "sum", "sum.c"]).current_dir(place.root()).status();
    assert!(built.is_ok_and(|s| s.success()));
    a_debugger_is_used(&place, "./sum", "sum.c:3").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn debugpy() {
    if !there("debuggers", &["python3", "debugpy"]) {
        return;
    }
    let source = "def add(a, b):\n    total = a + b\n    return total\n\n\nadd(3, 4)\n";
    let place = Place::new(&[("sum.py", source)]);
    a_debugger_is_used(&place, "python3 sum.py", "sum.py:3").await;
}

/// `code-arena upgrade --list` on a lock file of old: its table names the package, the version held and a newer one.
/// Which one is the newest is the registry's to say, and changes.
fn an_old_lock_file_is_due(place: &Place, package: &str, held: &str) {
    let o = place.program().args(["upgrade", "--list"]).output().expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    println!("{said}");
    let row = said.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|w| w.first() == Some(&package));
    let row = row.unwrap_or_else(|| panic!("no row of {package}: {said}"));
    assert_eq!(row[2], held, "{said}");
    let newer = row[3].trim_start_matches('v');
    assert!(newer != held && newer.starts_with(|c: char| c.is_ascii_digit()), "{said}");
}

#[test]
fn npm_says_what_is_due() {
    if !there("packages", &["npm"]) {
        return;
    }
    let lock = json!({"name": "old", "version": "1.0.0", "lockfileVersion": 3, "requires": true, "packages": {
        "": {"name": "old", "version": "1.0.0", "dependencies": {"left-pad": "^1.0.0"}},
        "node_modules/left-pad": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/left-pad/-/left-pad-1.0.0.tgz"}}});
    let place = Place::new(&[
        ("package.json", r#"{"name": "old", "version": "1.0.0", "dependencies": {"left-pad": "^1.0.0"}}"#),
        ("package-lock.json", &lock.to_string()),
    ]);
    an_old_lock_file_is_due(&place, "left-pad", "1.0.0");
}

#[test]
fn cargo_mutants_finds_the_fault_that_no_test_notices() {
    if !there("packages", &["cargo-mutants", "cargo"]) {
        return;
    }
    let place = Place::new(&[
        ("Cargo.toml", "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n"),
        ("Cargo.lock", "version = 3\n\n[[package]]\nname = \"sum\"\nversion = \"0.1.0\"\n"),
        (".gitignore", "target\n"),
        ("src/lib.rs", "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n"),
        ("tests/adds.rs", "#[test]\nfn adds() {\n    assert_eq!(sum::add(2, 0), 2);\n}\n"),
    ]);
    // Its test holds for `a - b` too, which is one of the faults the tool puts in.
    write(&place.root(), &[("src/lib.rs", "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n")]);
    let o = place.program().args(["test-strength", "--mutants"]).output().expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    println!("{said}");
    assert!(said.contains("that no test noticed") && said.contains("src/lib.rs:2:"), "{said}");
}

#[test]
fn a_group_that_is_asked_for_fails_where_its_tool_is_missing() {
    let none = tempfile::tempdir().expect("empty");
    let nothing = |t: &str| works_in(none.path().as_os_str(), t);
    let gopls = |required: &str| gate("servers", &["gopls"], required, &nothing);
    assert_eq!(gopls(""), Gate::Skips("skipped: no gopls here".into()));
    assert_eq!(gopls("debuggers"), Gate::Skips("skipped: no gopls here".into()));
    assert!(matches!(gopls("servers"), Gate::Fails(why) if why.contains("no gopls here")));
    assert!(matches!(gopls("debuggers, servers"), Gate::Fails(_)));
    for t in ["rust-analyzer", "typescript-language-server", "pyright", "gdb", "debugpy", "cargo-mutants", "npm"] {
        assert!(!nothing(t), "{t}");
    }
    assert_eq!(gate("servers", &["gopls"], "", &|_| true), Gate::Runs);
    assert!(matches!(gate("packages", &["npm"], "servers", &|_| true), Gate::Skips(_)));
    assert_eq!(gate("packages", &["npm"], "packages", &|_| true), Gate::Runs);
}

/// The weekly workflow's look at the system's timer, with a stand-in for systemctl: it passes where all of it works,
/// fails where the timer never starts, and says so where there is none to have.
#[cfg(target_os = "linux")]
#[test]
fn the_check_of_the_systems_timer_tells_the_three_apart() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/quality/timer_check.sh");
    let run = |systemctl: &str| {
        let home = tempfile::tempdir().expect("home");
        let put = |name: &str, text: &str| {
            // Written by a process of its own: another test's start could hold a file this one had open.
            let to = home.path().join("bin").join(name);
            let write = "mkdir -p \"${2%/*}\" && printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"";
            let ok = Command::new("sh").args(["-c", write, "sh", text]).arg(to).status().expect("sh");
            assert!(ok.success());
        };
        put("systemctl", systemctl);
        put("loginctl", "#!/bin/sh\necho Linger=no\n");
        let mut paths = vec![home.path().join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let o = Command::new("sh")
            .arg(&script)
            .arg(env!("CARGO_BIN_EXE_code-arena"))
            .env("PATH", std::env::join_paths(paths).expect("paths"))
            .env("HOME", home.path())
            .env("CODE_ARENA_HOME", home.path().join("arena"))
            .env_remove("ARENA_URL")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .expect("runs");
        let left = home.path().join(".config/systemd/user/code-arena-schedules.timer").exists();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        (o.status.code(), left, said)
    };
    let works = r#"#!/bin/sh
case "$*" in
  *disable*) rm -f "$HOME/on" ;;
  *enable*) touch "$HOME/on" ;;
  *is-active*) if [ -e "$HOME/on" ]; then echo active; else echo inactive; exit 3; fi ;;
esac
"#;
    let (code, left, said) = run(works);
    assert!(code == Some(0) && !left && said.contains("It was set up, seen, and taken away."), "{code:?} {said}");
    let (code, _, said) = run(&works.replace("touch", ": "));
    assert!(code == Some(1) && said.contains("::error::"), "{code:?} {said}");
    let (code, left, said) = run("#!/bin/sh\necho 'Failed to connect to bus: No medium found' >&2\nexit 1\n");
    assert!(code == Some(0) && !left && said.contains("::notice::Skipped: this machine keeps no timers"), "{said}");
}
