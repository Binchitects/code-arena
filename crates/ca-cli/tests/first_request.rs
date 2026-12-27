//! What the first request of a session costs, as the real binary sends it: the system message, the tool block (as
//! compact JSON), their sum, the number of tools and the skills note, each within a ceiling of its own. The
//! ceilings are the sizes at the head they were set from, plus 5%, so a lane that makes the prefix smaller passes
//! untouched and one that makes a part grow more than 5% fails here: raise a ceiling on purpose, or say it in
//! fewer words. Run with `--nocapture` to print the sizes.
//!
//! A fake `virsh` is put first on the PATH, so the VM tools are sent as they are on a machine with a hypervisor
//! (the biggest prefix a person has), whatever the machine the test runs on.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The sizes at the head these ceilings were set from (v0.9.0 plus the diagnostics source), before the 5%. The
/// edit_file and grep entries are the v1.0 ones: edit_file takes several edits, grep more options. read_file, grep
/// and read_result are the 1.8 ones: big files are read in pages, from the end, about a line and in outline, grep
/// counts lines by kind and inverts, kept results read from the end and by a regex (the outline and the log helpers
/// live in those tools so that the list does not grow).
const SYSTEM_AT_HEAD: usize = 10_515;
const TOOLS_AT_HEAD: usize = 26_035;
const SKILLS_AT_HEAD: usize = 8_760;
const TOOL_COUNT_AT_HEAD: usize = 37;

/// Each tool's definition as sent (compact JSON), at the head.
const TOOL_AT_HEAD: &[(&str, usize)] = &[
    ("read_file", 954),
    ("write_file", 723),
    ("edit_file", 819),
    ("list_dir", 344),
    ("glob", 456),
    ("grep", 982),
    ("run_shell", 940),
    ("command_output", 331),
    ("stop_command", 276),
    ("git", 410),
    ("plan", 1615),
    ("code_search", 597),
    ("code_symbol", 459),
    ("code_outline", 432),
    ("vm_list", 314),
    ("vm_power", 626),
    ("vm_snapshot", 685),
    ("vm_screenshot", 513),
    ("vm_run", 892),
    ("vm_copy", 955),
    ("vm_test", 1471),
    ("read_result", 712),
    ("session_search", 338),
    ("session_read", 292),
    ("search_sessions", 262),
    ("skill", 488),
    ("remember_project", 1016),
    ("skill_save", 1227),
    ("remember", 1039),
    ("recall", 406),
    ("search_history", 503),
    ("open_chat", 653),
    ("checklist_check", 547),
    ("goal_check", 593),
    ("task", 916),
    ("run_steps", 942),
    ("run_code", 2177),
];

/// Head plus 5%.
const fn ceiling(at_head: usize) -> usize {
    at_head + at_head / 20
}

/// The parts of a first request, in bytes.
#[derive(Debug)]
struct Parts {
    system: usize,
    tools: usize,
    tool_count: usize,
    skills: usize,
    /// Each tool's definition, by name.
    each: Vec<(String, usize)>,
}

fn parts(body: &Value) -> Parts {
    let messages = body["messages"].as_array().expect("messages");
    let system = messages.iter().find(|m| m["role"] == "system").expect("a system message");
    let text = match &system["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let tools = body["tools"].as_array().cloned().unwrap_or_default();
    let skills = text.find("Skills: ways of doing tasks").map_or(0, |at| {
        let rest = &text[at..];
        rest.find("\n\n").or_else(|| rest.find("\n<environment>")).map_or(rest.len(), |end| end + 1)
    });
    Parts {
        system: text.len(),
        tools: serde_json::to_vec(&Value::Array(tools.clone())).expect("json").len(),
        tool_count: tools.len(),
        skills,
        each: tools
            .iter()
            .map(|t| {
                (t["function"]["name"].as_str().unwrap_or("?").to_string(), serde_json::to_vec(t).expect("json").len())
            })
            .collect(),
    }
}

/// What is over its ceiling (a tool that is no more, or a new one with no figure, is not: they change the totals).
fn over(p: &Parts) -> Vec<String> {
    let mut over = Vec::new();
    let mut check = |what: &str, bytes: usize, at_head: usize| {
        if bytes > ceiling(at_head) {
            over.push(format!("{what} is {bytes} B, over {} (the head's {at_head} + 5%)", ceiling(at_head)));
        }
    };
    check("the system message", p.system, SYSTEM_AT_HEAD);
    check("the tool block", p.tools, TOOLS_AT_HEAD);
    check("the skills note", p.skills, SKILLS_AT_HEAD);
    check("system and tools together", p.system + p.tools, SYSTEM_AT_HEAD + TOOLS_AT_HEAD);
    for (name, bytes) in &p.each {
        if let Some((_, at_head)) = TOOL_AT_HEAD.iter().find(|(n, _)| n == name) {
            check(&format!("the tool {name}"), *bytes, *at_head);
        }
    }
    if p.tool_count > TOOL_COUNT_AT_HEAD {
        over.push(format!("{} tools, over the head's {TOOL_COUNT_AT_HEAD}", p.tool_count));
    }
    over
}

/// The first request body the program sends for `-p hi`, with a hypervisor on the PATH.
async fn first_request() -> Value {
    first_request_with(None).await
}

/// The same, with the person's `settings.json` as given.
async fn first_request_with(settings: Option<Value>) -> Value {
    let gateway = MockServer::start().await;
    let answer = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": "hello"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}})
    );
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(answer),
        )
        .mount(&gateway)
        .await;

    let home = tempfile::tempdir().expect("home");
    if let Some(s) = settings {
        std::fs::create_dir_all(home.path().join("config")).expect("config");
        std::fs::write(home.path().join("config/settings.json"), s.to_string()).expect("settings");
    }
    let project = tempfile::tempdir().expect("project");
    std::fs::create_dir(project.path().join(".git")).expect("a repository");
    let bin = tempfile::tempdir().expect("bin");
    let virsh = bin.path().join("virsh");
    std::fs::write(&virsh, "#!/bin/sh\nexit 0\n").expect("virsh");
    std::fs::set_permissions(&virsh, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let path_var = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap_or_default());

    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let out = c
        .args(["-p", "hi", "--output", "json", "-C"])
        .arg(project.path())
        .env("PATH", path_var)
        // No screen of the person's, on any machine: `screenshot` is offered where there is one.
        .env("SSH_CONNECTION", "x")
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = gateway.received_requests().await.expect("requests");
    let first = seen.iter().find(|r| r.url.path() == "/v1/chat/completions").expect("a chat request");
    let body: Value = serde_json::from_slice(&first.body).expect("a json body");
    // A captured request for scripts/quality/prefix_breakdown.py (set FIRST_REQUEST_OUT to a file).
    if let Ok(dest) = std::env::var("FIRST_REQUEST_OUT") {
        std::fs::write(dest, serde_json::to_vec_pretty(&body).expect("json")).expect("written");
    }
    body
}

#[tokio::test]
async fn the_first_request_stays_within_its_byte_ceilings() {
    let body = first_request().await;
    let p = parts(&body);
    println!(
        "first request: system {} B, tools {} B ({} tools), together {} B, skills note {} B",
        p.system,
        p.tools,
        p.tool_count,
        p.system + p.tools,
        p.skills
    );
    println!(
        "ceilings:      system {} B, tools {} B ({} tools), together {} B, skills note {} B",
        ceiling(SYSTEM_AT_HEAD),
        ceiling(TOOLS_AT_HEAD),
        TOOL_COUNT_AT_HEAD,
        ceiling(SYSTEM_AT_HEAD + TOOLS_AT_HEAD),
        ceiling(SKILLS_AT_HEAD)
    );
    let over = over(&p);
    assert!(over.is_empty(), "{}", over.join("\n"));
}

/// What edit_file by line number (`tools.editFormat`: lines) may cost over its text form.
const LINES_OVER_TEXT: usize = 250;

#[tokio::test]
async fn the_edit_format_changes_edit_file_alone_and_by_no_more_than_its_ceiling() {
    let tool = |body: &Value, name: &str| {
        let all = body["tools"].as_array().expect("tools");
        all.iter().find(|t| t["function"]["name"] == name).unwrap_or_else(|| panic!("{name}")).clone()
    };
    let text = first_request().await;
    let lines = first_request_with(Some(json!({"tools.editFormat": "lines"}))).await;
    let by_model = first_request_with(Some(json!({"tools.editFormatByModel": {"qwen": "lines"}}))).await;
    let size = |v: &Value| serde_json::to_vec(v).expect("json").len();
    let (was, is) = (tool(&text, "edit_file"), tool(&lines, "edit_file"));
    println!("edit_file: by text {} B, by line {} B", size(&was), size(&is));
    assert!(was["function"]["parameters"]["properties"]["tag"].is_null(), "by text, unless it is set");
    assert!(size(&is) <= size(&was) + LINES_OVER_TEXT, "{} B, over {} + {LINES_OVER_TEXT}", size(&is), size(&was));
    assert_eq!(tool(&by_model, "edit_file"), is);
    assert_eq!(tool_names(&lines), tool_names(&text));
    for name in tool_names(&text).iter().filter(|n| *n != "edit_file") {
        assert_eq!(tool(&lines, name), tool(&text, name));
    }
    let system = |b: &Value| b["messages"][0]["content"].to_string();
    assert!(system(&text).contains("old_string") && !system(&text).contains("k7fd"));
    assert!(system(&lines).contains("k7fd") && system(&lines).len() <= system(&text).len());
}

#[test]
fn a_tool_or_the_skills_note_that_grows_more_than_five_percent_fails() {
    let head = Parts {
        system: SYSTEM_AT_HEAD,
        tools: TOOLS_AT_HEAD,
        tool_count: TOOL_COUNT_AT_HEAD,
        skills: SKILLS_AT_HEAD,
        each: TOOL_AT_HEAD.iter().map(|(n, b)| (n.to_string(), *b)).collect(),
    };
    assert!(over(&head).is_empty());
    assert_eq!(ceiling(10_000), 10_500);

    // Exactly 5% passes, one byte more fails.
    let mut grown = Parts { skills: ceiling(SKILLS_AT_HEAD), ..head };
    assert!(over(&grown).is_empty());
    grown.skills += 1;
    assert_eq!(over(&grown).len(), 1, "{:?}", over(&grown));
    assert!(over(&grown)[0].contains("skills note"));

    // One tool 6% bigger fails on its own, though the block's total (a single tool is small) stays inside.
    let mut grown = Parts { each: TOOL_AT_HEAD.iter().map(|(n, b)| (n.to_string(), *b)).collect(), ..grown };
    grown.skills = SKILLS_AT_HEAD;
    grown.each[0].1 = TOOL_AT_HEAD[0].1 * 106 / 100;
    let said = over(&grown);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("read_file"), "{said:?}");
}

/// A fake MCP server over HTTP: long instructions and many tools.
struct Mcp;

const MCP_TOOLS: usize = 40;

fn mcp_instructions() -> String {
    (1..=150)
        .map(|i| format!("Rule {i:03}: ask the warehouse before you move stock, and write down why you did.\n\n"))
        .collect()
}

impl wiremock::Respond for Mcp {
    fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
        let b: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let answer = |result: Value| {
            ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result}))
        };
        match (r.method.as_str(), b["method"].as_str()) {
            ("POST", Some("initialize")) => {
                answer(json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "stock"}, "instructions": mcp_instructions()}))
            }
            ("POST", Some("tools/list")) => {
                let tools: Vec<Value> = (1..=MCP_TOOLS)
                    .map(|i| json!({"name": format!("stock_tool_{i:02}"),
                        "description": format!("Moves the stock of shelf {i} from one warehouse to another, counts what is left there, and says exactly what was moved."),
                        "inputSchema": {"type": "object", "properties": {"shelf": {"type": "string"}}}}))
                    .collect();
                answer(json!({"tools": tools}))
            }
            ("GET", _) => ResponseTemplate::new(405),
            _ => ResponseTemplate::new(202),
        }
    }
}

/// The first request in a window of `window` tokens with the fake server configured, and `more` settings.
async fn with_server(window: u64, more: Value) -> Value {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any()).respond_with(Mcp).mount(&server).await;
    let mut settings =
        json!({"agent.context": window, "mcp.coreIntelTools": false, "mcpServers": {"stock": {"url": server.uri()}}});
    for (k, v) in more.as_object().expect("settings") {
        settings[k] = v.clone();
    }
    first_request_with(Some(settings)).await
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap_or("?").to_string())
        .collect()
}

/// The note of the server's joining, as the request holds it.
fn server_note(body: &Value) -> String {
    body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["content"].as_str())
        .find(|c| c.starts_with("(Code Arena: stock joined."))
        .expect("the server's note")
        .to_string()
}

fn sizes(what: &str, body: &Value) {
    let p = parts(body);
    let messages: usize =
        body["messages"].as_array().expect("messages").iter().skip(1).map(|m| m.to_string().len()).sum();
    println!(
        "{what}: system {} B, tools {} B ({} tools), messages {messages} B, body {} B",
        p.system,
        p.tools,
        p.tool_count,
        body.to_string().len()
    );
}

/// The tools of a first request where the window is large, in order, as they were before small windows got fewer.
const WIDE_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "glob",
    "grep",
    "run_shell",
    "command_output",
    "stop_command",
    "git",
    "plan",
    "backlog",
    "code_search",
    "code_symbol",
    "code_outline",
    "read_result",
    "session_search",
    "session_read",
    "search_sessions",
    "skill",
    "remember_project",
    "skill_save",
    "remember",
    "memory_edit",
    "recall",
    "search_history",
    "open_chat",
    "checklist_check",
    "goal_check",
    "task",
    "run_steps",
    "run_code",
    "load_tools",
];

const CORE: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "glob",
    "grep",
    "run_shell",
    "command_output",
    "stop_command",
    "plan",
    "read_result",
    "skill",
    "task",
    "load_tools",
];

#[tokio::test]
async fn a_small_window_gets_the_core_tools_and_short_notes() {
    let body = with_server(16_384, json!({})).await;
    sizes("16K", &body);
    println!("16K tools: {:?}", tool_names(&body));
    assert_ne!(body["tool_choice"], "none", "no summary before the first answer");
    let mut names = tool_names(&body);
    names.sort();
    let mut core: Vec<String> = CORE.iter().map(|s| s.to_string()).collect();
    core.sort();
    assert_eq!(names, core);
    let load = body["tools"].as_array().expect("tools").last().expect("load_tools").to_string();
    for listed in ["git", "skill_save", "remember_project", "run_code", "vm_list"] {
        assert!(load.contains(listed), "{listed} in {load}");
    }
    let note = server_note(&body);
    // 8% of 16,384 tokens at 3.5 characters a token.
    assert!(note.chars().count() <= 4_587, "{} characters", note.chars().count());
    assert!(note.contains("Rule 001") && !note.contains("Rule 150"), "{note}");
    assert!(note.contains("mcp__stock__stock_tool_01, ") && note.contains("mcp__stock__stock_tool_40"), "{note}");
    assert!(!note.contains("Moves the stock"), "names only: {note}");
    assert!(note.contains("read_result {\"id\":\"r1\"}"), "{note}");
}

#[tokio::test]
async fn a_large_window_gets_what_it_did_before() {
    let body = with_server(131_072, json!({})).await;
    sizes("131K", &body);
    println!("131K tools: {:?}", tool_names(&body));
    assert_eq!(tool_names(&body), WIDE_TOOLS);
    let lines: String = (1..=MCP_TOOLS)
        .map(|i| format!("- mcp__stock__stock_tool_{i:02}: Moves the stock of shelf {i} from one warehouse to another, counts what is left there, and says exactly what was moved.\n"))
        .collect();
    let want = format!(
        "(Code Arena: stock joined. Its instructions: {} These of its tools are listed, not loaded: call load_tools with their names to use them (or call one by name).\n{lines})",
        mcp_instructions().trim()
    );
    assert_eq!(server_note(&body), want);
}

#[tokio::test]
async fn the_fewer_tools_stop_at_forty_thousand_tokens() {
    assert_eq!(tool_names(&with_server(39_999, json!({})).await).len(), CORE.len());
    assert_eq!(tool_names(&with_server(40_000, json!({})).await), WIDE_TOOLS);
}

#[tokio::test]
async fn on_demand_chars_of_zero_keeps_every_tool_in_a_small_window() {
    let body = with_server(16_384, json!({"tools.onDemandChars": 0})).await;
    let names = tool_names(&body);
    for t in ["git", "skill_save", "run_code", "mcp__stock__stock_tool_40"] {
        assert!(names.iter().any(|n| n == t), "{t} in {names:?}");
    }
}

/// A fake MCP server that is `after` late to agree the protocol: instructions and one tool, named for it.
struct Late {
    name: &'static str,
    after: Duration,
}

impl wiremock::Respond for Late {
    fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
        let b: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let answer = |result: Value| {
            ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result}))
        };
        match (r.method.as_str(), b["method"].as_str()) {
            ("POST", Some("initialize")) => answer(json!({"protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}}, "serverInfo": {"name": self.name},
                "instructions": format!("Ask {} first.", self.name)}))
            .set_delay(self.after),
            ("POST", Some("tools/list")) => answer(json!({"tools": [{"name": format!("{}_tool", self.name),
                "description": "A tool.", "inputSchema": {"type": "object"}}]})),
            ("GET", _) => ResponseTemplate::new(405),
            _ => ResponseTemplate::new(202),
        }
    }
}

/// The tool block and the servers' notes of a first request, with two servers that late to connect.
async fn with_two_servers(alpha: u64, beta: u64) -> (Value, Vec<String>) {
    let mut fakes = Vec::new();
    let mut servers = json!({});
    for (name, after) in [("alpha", alpha), ("beta", beta)] {
        let server = MockServer::start().await;
        let late = Late { name, after: Duration::from_millis(after) };
        Mock::given(wiremock::matchers::any()).respond_with(late).mount(&server).await;
        servers[name] = json!({"url": server.uri()});
        fakes.push(server);
    }
    let body = first_request_with(Some(json!({"agent.context": 131_072, "mcp.arenaTools": false,
        "mcp.coreIntelTools": false, "mcp.context7": false, "mcpServers": servers})))
    .await;
    let notes = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["content"].as_str())
        .filter(|c| c.starts_with("(Code Arena: alpha joined.") || c.starts_with("(Code Arena: beta joined."))
        .map(str::to_string)
        .collect();
    (body["tools"].clone(), notes)
}

#[tokio::test]
async fn the_tools_and_notes_do_not_depend_on_which_server_connects_first() {
    let (tools, notes) = with_two_servers(700, 0).await;
    let (tools_again, notes_again) = with_two_servers(0, 700).await;
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("alpha joined.") && notes[1].contains("beta joined."), "{notes:?}");
    assert_eq!(notes, notes_again);
    let body = json!({"tools": tools});
    let names = tool_names(&body);
    let at = |n: &str| names.iter().position(|t| t == n).unwrap_or_else(|| panic!("{n} in {names:?}"));
    assert!(at("mcp__alpha__alpha_tool") < at("mcp__beta__beta_tool"), "{names:?}");
    assert_eq!(body["tools"].to_string(), tools_again.to_string());
}
