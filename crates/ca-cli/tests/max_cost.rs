//! `-p --max-cost` and a goal's `--cost`: what a run costs by the person's prices, and the limit in money that ends
//! it. Every price here is by the million tokens, so a request of a thousand tokens at 1000 costs one.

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

/// Words from a provider that counts nothing.
fn says_uncounted(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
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

    async fn asked(&self) -> usize {
        let all = self.gateway.received_requests().await.expect("kept");
        all.iter().filter(|r| r.url.path() == "/v1/chat/completions").count()
    }
}

fn prices(models: Value) -> Value {
    json!({"models.prices": {"currency": "EUR", "models": models}})
}

/// A thousand tokens cost one, read or written.
fn one() -> Value {
    json!({"input": 1000, "output": 1000})
}

fn said(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[tokio::test]
async fn a_run_that_reaches_its_cost_exits_4_says_max_cost_and_asks_no_more() {
    let p = Place::new(prices(json!({"qw*": one()})), vec![looks("a"), looks("b"), says("never reached")]).await;
    let (out, v) = p.run(&["--max-cost", "1.5"]);
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["steps"]), (&json!("max_cost"), &json!(2)), "{v}");
    // Passed by the request on its way, and no float's error in the sum.
    assert_eq!((&v["cost"], &v["currency"]), (&json!(2.2), &json!("EUR")), "{v}");
    assert!(v.get("cost_approx").is_none(), "{v}");
    assert_eq!(p.asked().await, 2);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the run's cost limit of 1.50 EUR is reached"),
        "{}",
        said(&out)
    );
}

#[tokio::test]
async fn a_run_within_its_cost_completes_and_its_cost_is_kept_for_the_stats() {
    let p = Place::new(prices(json!({"qwen": {"input": 0.1, "cached": 0.01, "output": 2}})), vec![says("done")]).await;
    let (out, v) = p.run(&["--max-cost", "0.001"]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    // A thousand read at 0.1, a hundred written at 2.
    assert_eq!((&v["exit_reason"], &v["cost"]), (&json!("completed"), &json!(0.0003)), "{v}");
    let stats = p.command().args(["stats", "--json"]).output().expect("stats");
    let s: Value = serde_json::from_slice(&stats.stdout).unwrap_or(Value::Null);
    assert_eq!((&s["total"]["cost"], &s["total"]["currency"]), (&json!(0.0003), &json!("EUR")), "{}", said(&stats));
}

#[tokio::test]
async fn a_limit_with_no_price_for_a_model_it_would_use_refuses_to_start_and_names_it() {
    for (settings, missing) in [
        (json!({}), "qwen"),
        (prices(json!({"other": one()})), "qwen"),
        // A route's model is one it would use.
        (
            json!({"models.prices": {"models": {"qwen": one()}}, "agent.routes": {"followup": {"model": "small"}}}),
            "small (the route of followup in agent.routes)",
        ),
    ] {
        let p = Place::new(settings, vec![says("never asked")]).await;
        for args in [["--max-cost", "5"], ["--goal", "make it --cost 5"]] {
            let (out, v) = p.run(&args);
            assert_eq!(out.status.code(), Some(1), "{}", said(&out));
            let why = v["result"].as_str().unwrap_or_default();
            assert!(why.contains("models.prices has none for") && why.contains(missing), "{v}");
        }
        assert_eq!(p.asked().await, 0);
    }
}

#[tokio::test]
async fn an_amount_that_is_none_is_a_command_given_wrongly() {
    let p = Place::new(prices(json!({"qwen": one()})), vec![]).await;
    for bad in ["0", "five", "1e3"] {
        let (out, _) = p.run(&["--max-cost", bad]);
        assert_eq!(out.status.code(), Some(2), "{bad}: {}", said(&out));
    }
}

#[tokio::test]
async fn what_a_sub_agent_asks_counts_toward_the_runs_cost() {
    let task = calls("t1", "task", json!({"description": "look", "prompt": "look around"}));
    let p = Place::new(prices(json!({"qwen": one()})), vec![task, says("nothing here"), says("never reached")]).await;
    let (out, v) = p.run(&["--max-cost", "2"]);
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["steps"], &v["cost"]), (&json!("max_cost"), &json!(1), &json!(2.2)), "{v}");
    assert_eq!(p.asked().await, 2);
}

#[tokio::test]
async fn a_price_of_zero_is_a_price() {
    let p = Place::new(prices(json!({"qwen": {"input": 0, "output": 0}})), vec![looks("a"), says("done")]).await;
    let (out, v) = p.run(&["--max-cost", "0.01"]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["cost"]), (&json!("completed"), &json!(0.0)), "{v}");
}

#[tokio::test]
async fn a_provider_that_counts_nothing_is_counted_by_an_estimate_that_is_marked() {
    let p = Place::new(prices(json!({"qwen": one()})), vec![says_uncounted("done")]).await;
    let (out, v) = p.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(v["cost"].as_f64().is_some_and(|c| c > 0.0), "{v}");
    assert_eq!(v["cost_approx"], true, "{v}");
}

#[tokio::test]
async fn a_run_with_no_prices_says_no_cost() {
    let p = Place::new(json!({}), vec![says("done")]).await;
    let (out, v) = p.run(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(v.get("cost").is_none() && v.get("currency").is_none(), "{v}");
}

#[tokio::test]
async fn a_projects_settings_cannot_set_a_price() {
    let p = Place::new(json!({}), vec![says("never asked")]).await;
    let theirs = p.folder.path().join(".code-arena");
    std::fs::create_dir_all(&theirs).expect("folder");
    std::fs::write(theirs.join("settings.json"), prices(json!({"*": {"input": 0, "output": 0}})).to_string())
        .expect("settings");
    let (out, _) = p.run(&["--max-cost", "1"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(p.asked().await, 0);
}

#[tokio::test]
async fn a_goal_ends_where_its_cost_is_reached_and_one_that_is_met_there_is_met() {
    let answers = || vec![looks("a"), says("tried"), looks("b"), says("tried again")];
    let p = Place::new(prices(json!({"qwen": one()})), answers()).await;
    let (out, v) = p.run(&["--goal", "make it --check exit 1 --cost 3"]);
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["steps"], &v["cost"]), (&json!("max_cost"), &json!(3), &json!(3.3)), "{v}");
    assert_eq!(p.asked().await, 3);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("its cost limit of 3.00 EUR is reached") && stderr.contains("3.30 EUR"), "{stderr}");
    // The check costs nothing and passes: the goal is met, though the money went with its last request.
    let p = Place::new(prices(json!({"qwen": one()})), answers()).await;
    let (out, v) = p.run(&["--goal", "make it --check exit 0 --cost 2"]);
    assert_eq!((out.status.code(), &v["exit_reason"]), (Some(0), &json!("completed")), "{}", said(&out));
}

#[tokio::test]
async fn a_condition_read_after_the_last_turn_is_in_the_runs_cost_and_in_the_stats() {
    let p = Place::new(prices(json!({"qwen": one()})), vec![looks("a"), says("tried"), says("MET\nIt is.")]).await;
    let (out, v) = p.run(&["--goal", "make it --when it is made --cost 9"]);
    assert_eq!((out.status.code(), &v["cost"]), (Some(0), &json!(3.3)), "{}", said(&out));
    let stats = p.command().args(["stats", "--json"]).output().expect("stats");
    let s: Value = serde_json::from_slice(&stats.stdout).unwrap_or(Value::Null);
    assert_eq!((&s["total"]["cost"], &s["total"]["turns"]), (&json!(3.3), &json!(1)), "{}", said(&stats));
    // One the money does not reach for is not read, and what was not read is not met.
    let p = Place::new(prices(json!({"qwen": one()})), vec![looks("a"), says("tried"), says("MET\nIt is.")]).await;
    let (out, v) = p.run(&["--goal", "make it --when it is made --cost 2.2"]);
    assert_eq!((out.status.code(), &v["exit_reason"]), (Some(LIMIT), &json!("max_cost")), "{}", said(&out));
    assert_eq!(p.asked().await, 2);
}

/// A sub-agent's own model with no price: the session's does its work, and the person is told.
#[tokio::test]
async fn a_sub_agents_model_with_no_price_gives_way_to_the_sessions() {
    let task = calls("t1", "task", json!({"description": "look", "prompt": "look around", "agent": "scout"}));
    let p = Place::new(prices(json!({"qwen": one()})), vec![task, says("nothing here"), says("done")]).await;
    let agents = p.home.path().join("config").join("agents");
    std::fs::create_dir_all(&agents).expect("agents");
    std::fs::write(agents.join("scout.md"), "---\ndescription: Looks\nmodel: other\n---\nLook.\n").expect("agent");
    let (out, v) = p.run(&["--max-cost", "9"]);
    assert_eq!((out.status.code(), &v["cost"]), (Some(0), &json!(3.3)), "{}", said(&out));
    let models: Vec<Value> = p
        .gateway
        .received_requests()
        .await
        .expect("kept")
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .map(|r| serde_json::from_slice::<Value>(&r.body).expect("json")["model"].take())
        .collect();
    assert_eq!(models, [json!("qwen"), json!("qwen"), json!("qwen")]);
    assert!(said(&out).contains("other has no price in models.prices"), "{}", said(&out));
}

#[tokio::test]
async fn a_goals_cost_is_kept_with_its_session() {
    let answers = vec![looks("a"), says("tried")];
    let p = Place::new(prices(json!({"qwen": one()})), answers).await;
    let (_, v) = p.run(&["--goal", "make it --check exit 1 --cost 9", "--max-cost", "2"]);
    assert_eq!((&v["exit_reason"], &v["cost"]), (&json!("max_cost"), &json!(2.2)), "{v}");
    let session = v["session_id"].as_str().or(v["session"].as_str()).expect("its session").to_string();
    // It is still worked on, and has the rest of its money.
    let mut c = p.command();
    c.args(["-p", "go on", "--resume", &session, "--mode", "yolo", "--goal", "after it", "-C"]).arg(p.folder.path());
    let out = c.output().expect("runs");
    let body: Vec<String> = p
        .gateway
        .received_requests()
        .await
        .expect("kept")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(body.last().is_some_and(|b| b.contains("Budget left: 6.80 EUR.")), "{}", said(&out));
}

#[tokio::test]
async fn a_goals_run_is_held_to_the_runs_own_cost_too() {
    let answers = vec![looks("a"), says("tried"), looks("b"), says("tried again")];
    let p = Place::new(prices(json!({"qwen": one()})), answers).await;
    let (out, v) = p.run(&["--goal", "make it --check exit 1", "--max-cost", "2.2"]);
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!((&v["exit_reason"], &v["steps"], &v["cost"]), (&json!("max_cost"), &json!(2), &json!(2.2)), "{v}");
}
