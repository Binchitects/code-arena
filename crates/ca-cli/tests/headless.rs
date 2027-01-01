//! A run a program starts and reads: `--max-tokens`, `--skills`, `--job-file`, `--result-file` and `report_finding`
//! (docs/headless.md). Every answer of the stand-in model used 1,100 tokens (1,000 read, 100 written).

use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// `run::LIMIT`.
const LIMIT: i32 = 4;

/// A model that answers one scripted event stream per request, and refuses every request past its last answer.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        match self.0.get(i) {
            None => ResponseTemplate::new(400).set_body_json(
                json!({"error": {"message": format!("The test's script has no answer for request {}.", i + 1)}}),
            ),
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.to_string()),
        }
    }
}

/// An answer that read a thousand tokens and wrote a hundred.
fn sse(event: Value) -> String {
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 100}});
    format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n")
}

fn says(text: &str) -> String {
    sse(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

fn calls(id: &str, tool: &str, args: Value) -> String {
    let args = args.to_string();
    sse(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": tool,
                "arguments": args}}]}, "finish_reason": "tool_calls"}]}))
}

fn looks(id: &str) -> String {
    calls(id, "list_dir", json!({"path": "."}))
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: MockServer,
}

impl Place {
    /// The person's settings, and a model that answers these.
    async fn new(settings: Value, answers: Vec<String>) -> Place {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        let gateway = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(Script(answers, AtomicUsize::new(0)))
            .mount(&gateway)
            .await;
        Place { home, folder: tempfile::tempdir().expect("folder"), gateway }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", self.home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
        for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
            c.env_remove(v);
        }
        c.env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", self.gateway.uri())
            .env("ARENA_MODEL", "qwen");
        c
    }

    /// `-p PROMPT` with these arguments: how it ended, and its result.
    fn run(&self, args: &[&str]) -> (Output, Value) {
        let mut c = self.command();
        c.args(["-p", "look around", "--mode", "yolo", "--output", "json"])
            .args(args)
            .arg("-C")
            .arg(self.folder.path());
        let out = c.output().expect("runs");
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out, v)
    }

    /// The requests to the model, in order.
    async fn requests(&self) -> Vec<Request> {
        let all = self.gateway.received_requests().await.expect("kept");
        all.into_iter().filter(|r| r.url.path() == "/v1/chat/completions").collect()
    }

    async fn asked(&self) -> usize {
        let all = self.gateway.received_requests().await.expect("kept");
        all.iter().filter(|r| r.url.path() == "/v1/chat/completions").count()
    }
}

fn said(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[tokio::test]
async fn a_run_that_uses_its_tokens_exits_4_says_max_tokens_and_asks_no_more_and_needs_no_prices() {
    let p = Place::new(json!({}), vec![looks("a"), looks("b"), says("never reached")]).await;
    let (out, v) = p.run(&["--max-tokens", "1500"]);
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["steps"]), (&json!("max_tokens"), &json!(2)), "{v}");
    assert_eq!(p.asked().await, 2);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the run's token limit of 1500 is reached"),
        "{}",
        said(&out)
    );
    // Enough tokens: it completes.
    let p = Place::new(json!({}), vec![says("done")]).await;
    let (out, v) = p.run(&["--max-tokens", "5000"]);
    assert_eq!((out.status.code(), &v["exit_reason"]), (Some(0), &json!("completed")), "{}", said(&out));
}

#[tokio::test]
async fn the_result_file_holds_the_findings_the_agent_reported_the_checklist_and_the_transcript() {
    let finding = json!({"path": "src/a.rs", "line": 3, "cwe": "CWE-89", "severity": "high",
        "title": "SQL built from input", "evidence": "format! of the name into the query", "fix": "bind it"});
    let p = Place::new(json!({}), vec![calls("f1", "report_finding", finding), says("Reviewed: one finding.")]).await;
    let file = p.folder.path().join("out/result.json");
    let (out, v) = p.run(&["--result-file", file.to_str().expect("path")]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let r: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("the file")).expect("json");
    assert_eq!(r["exit_reason"], "completed", "{r}");
    assert_eq!(r["result"], v["result"]);
    assert_eq!(
        r["findings"],
        json!([{"path": "src/a.rs", "line": 3, "cwe": "CWE-89", "severity": "high",
        "title": "SQL built from input", "evidence": "format! of the name into the query", "fix": "bind it"}])
    );
    assert!(r["checklist"].is_array());
    let transcript = serde_json::to_string(&r["transcript"]).expect("text");
    assert!(transcript.contains("look around") && transcript.contains("Reviewed: one finding."), "{transcript}");
    assert_eq!(r["tokens_used"], 2200);
    // A bad finding is refused to the model, not kept.
    let p = Place::new(json!({}), vec![calls("f1", "report_finding", json!({"path": "../x", "line": 1})), says("ok")])
        .await;
    let file = p.folder.path().join("result.json");
    p.run(&["--result-file", file.to_str().expect("path")]);
    let r: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("the file")).expect("json");
    assert_eq!(r["findings"], json!([]), "{r}");
    // Without a result file the agent is not given the tool.
    let p = Place::new(json!({}), vec![says("ok")]).await;
    p.run(&[]);
    let body = String::from_utf8_lossy(&p.requests().await[0].body).into_owned();
    assert!(!body.contains("report_finding"));
}

#[tokio::test]
async fn a_job_file_gives_the_prompt_and_limits_and_skills_limits_the_skills_the_model_is_told_of() {
    let p = Place::new(json!({}), vec![looks("a"), looks("b"), says("never reached")]).await;
    let job = p.folder.path().join("job.json");
    std::fs::write(&job, json!({"prompt": "Review the parser", "skills": ["debug"], "maxTokens": 1500}).to_string())
        .expect("job");
    let mut c = p.command();
    c.args(["--job-file"]).arg(&job).args(["--mode", "yolo", "--output", "json", "-C"]).arg(p.folder.path());
    let out = c.output().expect("runs");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_eq!((out.status.code(), &v["exit_reason"]), (Some(LIMIT), &json!("max_tokens")), "{}", said(&out));
    let first = p.requests().await;
    let body = String::from_utf8_lossy(&first[0].body).into_owned();
    assert!(body.contains("Review the parser"), "the job prompt is the prompt: {}", &body[..body.len().min(3000)]);
    assert!(body.contains("debug"), "the allowed skill is in the note");
    assert!(!body.contains("codemod") && !body.contains("release-notes"), "the other skills are not");
    // A job with a key it does not know is refused before anything is asked.
    std::fs::write(&job, r#"{"maxToken": 1}"#).expect("job");
    let mut c = p.command();
    c.args(["--job-file"]).arg(&job).arg("-C").arg(p.folder.path());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
    assert!(said(&out).contains("is not a job"), "{}", said(&out));
}
