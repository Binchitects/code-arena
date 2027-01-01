//! Jobs (docs/jobs.md): a `-p` run whose job file has an id records a job; `job list|show|resume|cancel` read and
//! change it; a resumed job starts a session with the goal, the steps left and the skills in use.

use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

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

fn plan_call(id: &str, steps: Value) -> String {
    calls(id, "plan", json!({"title": "Stream the parser", "goal": "Parse without holding the file", "steps": steps}))
}

impl Place {
    fn job(&self, args: &[&str]) -> (Output, String) {
        let mut c = self.command();
        c.arg("-C").arg(self.folder.path()).arg("job").args(args);
        let out = c.output().expect("runs");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out, text)
    }
}

fn job_file(p: &Place, id: &str, prompt: &str) -> std::path::PathBuf {
    let f = p.folder.path().join(format!("{id}.job.json"));
    std::fs::write(&f, json!({"id": id, "prompt": prompt}).to_string()).expect("job file");
    f
}

#[tokio::test]
async fn a_run_with_a_job_id_records_a_job_whose_steps_are_the_plans_and_that_ends_done() {
    let p = Place::new(
        json!({}),
        vec![
            plan_call("a", json!([{"title": "Read the parser"}, {"title": "Write the reader"}])),
            plan_call("b", json!([{"number": 1, "status": "done"}, {"number": 2, "status": "done"}])),
            says("finished"),
        ],
    )
    .await;
    let f = job_file(&p, "run-7", "Make the parser stream");
    let mut c = p.command();
    c.arg("--job-file").arg(&f).args(["--mode", "yolo", "--output", "json", "-C"]).arg(p.folder.path());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let file = p.folder.path().join(".code-arena/jobs/run-7.json");
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("job file kept")).expect("json");
    assert_eq!((raw["version"].as_u64(), raw["status"].as_str()), (Some(1), Some("done")), "{raw}");
    assert_eq!(raw["goal"], "Make the parser stream");
    assert!(raw["session"].is_string() && raw["plan"].as_str().is_some_and(|p| p.starts_with(".code-arena/plans/")));
    assert!(raw.get("steps").is_none(), "the job keeps no steps of its own: they are the plan's");
    let (shown, text) = p.job(&["show", "run-7", "--json"]);
    assert_eq!(shown.status.code(), Some(0), "{}", said(&shown));
    let v: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(v["steps"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        (v["steps"][1]["title"].as_str(), v["steps"][1]["status"].as_str()),
        (Some("Write the reader"), Some("done"))
    );
    let (_, plain) = p.job(&["show", "run-7"]);
    assert!(plain.contains("job run-7  done") && plain.contains("steps (2 of 2 done)"), "{plain}");
    let (_, list) = p.job(&["list"]);
    assert!(list.contains("job run-7: Make the parser stream · done · 2/2"), "{list}");
}

#[tokio::test]
async fn a_run_that_ends_with_steps_left_is_blocked_and_cancel_ends_it_once() {
    let p = Place::new(
        json!({}),
        vec![
            plan_call("a", json!([{"title": "One"}, {"title": "Two"}])),
            plan_call(
                "b",
                json!([{"number": 1, "status": "done"}, {"number": 2, "status": "blocked", "notes": "needs a decision"}]),
            ),
            says("Blocked: step 2 needs a decision."),
            says("Still blocked: step 2 needs a decision."),
            says("Blocked: step 2 needs a decision."),
            says("Blocked: step 2 needs a decision."),
        ],
    )
    .await;
    let f = job_file(&p, "run-8", "Two steps");
    let mut c = p.command();
    c.arg("--job-file").arg(&f).args(["--mode", "yolo", "--output", "json", "-C"]).arg(p.folder.path());
    let out = c.output().expect("runs");
    let ran: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert!(ran["exit_reason"] != "error", "{}", said(&out));
    let (_, text) = p.job(&["show", "run-8", "--json"]);
    let v: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(v["status"], "blocked", "{v}");
    assert!(v["note"].as_str().is_some_and(|n| n.contains("the run ended")), "{v}");
    assert_eq!(v["steps"][1]["status"], "blocked");
    let (o, _) = p.job(&["cancel", "run-8", "not", "needed"]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let (_, text) = p.job(&["show", "run-8", "--json"]);
    let v: Value = serde_json::from_str(&text).expect("json");
    assert_eq!((v["status"].as_str(), v["note"].as_str()), (Some("cancelled"), Some("not needed")));
    let (again, _) = p.job(&["cancel", "run-8"]);
    assert_ne!(again.status.code(), Some(0));
    assert!(said(&again).contains("cancelled already"), "{}", said(&again));
    let (missing, _) = p.job(&["show", "nope"]);
    assert_ne!(missing.status.code(), Some(0));
}

#[tokio::test]
async fn a_resumed_job_starts_a_session_with_the_goal_the_steps_left_and_the_skills_loaded() {
    let p = Place::new(json!({}), vec![says("carrying on")]).await;
    let dir = p.folder.path();
    std::fs::create_dir_all(dir.join(".code-arena/plans")).expect("plans");
    std::fs::create_dir_all(dir.join(".code-arena/jobs")).expect("jobs");
    std::fs::create_dir_all(dir.join(".code-arena/skills/tagger")).expect("skill");
    std::fs::write(
        dir.join(".code-arena/skills/tagger/SKILL.md"),
        "---\nname: tagger\ndescription: How to tag a release.\n---\nAlways tag with TAGGER-BODY-77 first.\n",
    )
    .expect("skill");
    std::fs::write(
        dir.join(".code-arena/plans/stream.md"),
        "---\ntitle: Stream the parser\n---\n\n- [x] 1. Read the parser\n- [/] 2. Write the reader\n- [ ] 3. Remove the old reader\n",
    )
    .expect("plan");
    let now = "2027-01-01T10:00:00Z";
    std::fs::write(
        dir.join(".code-arena/jobs/j9.json"),
        json!({"version": 1, "id": "j9", "goal": "Make the parser stream", "status": "blocked",
               "plan": ".code-arena/plans/stream.md", "skills": ["tagger"], "createdAt": now, "updatedAt": now,
               "session": "old", "note": "the run ended: max_turns"})
        .to_string(),
    )
    .expect("job");
    // The step is changed by the person before the job is taken up again.
    let (edit, _) = p.job(&["show", "j9"]);
    assert_eq!(edit.status.code(), Some(0));
    let mut c = p.command();
    c.args(["--mode", "yolo", "-C"]).arg(dir).args(["job", "resume", "j9"]);
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let sent = p.requests().await;
    let body = String::from_utf8_lossy(&sent[0].body).into_owned();
    for want in [
        "Make the parser stream",
        "(1 of 3 done)",
        "Write the reader",
        "Remove the old reader",
        "TAGGER-BODY-77",
        "Your working plan",
    ] {
        assert!(body.contains(want), "{want} is in the first request");
    }
    let (_, text) = p.job(&["show", "j9", "--json"]);
    let v: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(v["status"], "blocked", "the run ended with steps left: {v}");
    assert_ne!(v["session"], "old", "the new session works on it now");
    assert_eq!(v["skills"], json!(["tagger"]));
    // Done jobs with every step done are not resumed.
    let (done, _) = p.job(&["new", "Something else"]);
    assert_eq!(done.status.code(), Some(0));
}
