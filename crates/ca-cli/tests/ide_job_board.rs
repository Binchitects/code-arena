//! The IDE's jobs and skills messages against the program as a page runs it: `job_list`, `job_get`, `job_step`
//! (the step edit lands in the plan's file), `job_cancel`, `job_resume` (the goal, the steps left and the skills are
//! the next turn's message) and `tasks{job}`; and `skills` with `skill_off` (a skill that is off is listed, marked,
//! and left out of what the model reads).

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

thread_local! {
    /// The messages passed over, for [`event`] (the test runs on one thread).
    static PASSED: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
            PASSED.with_borrow_mut(|p| p.push(v));
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// What the model was asked so far, request by request.
async fn bodies_of(g: &wiremock::MockServer) -> Vec<String> {
    let all = g.received_requests().await.expect("kept");
    all.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect()
}

struct Says;

impl wiremock::Respond for Says {
    fn respond(&self, _req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let event = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// A folder with a trusted root, a gateway and the IDE on it.
async fn start(setup: impl FnOnce(&Path)) -> (Kill, Page, tempfile::TempDir, std::path::PathBuf, wiremock::MockServer) {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Says).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "yolo", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off", "skills.builtIn": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    setup(&root);
    let (kill, page) = ide(home.path(), &root, &gateway.uri()).await;
    // The folder's tempdir is kept by the home's owner below.
    std::mem::forget(folder);
    (kill, page, home, root, gateway)
}

fn write_job(root: &Path, id: &str, skills: &[&str]) {
    std::fs::create_dir_all(root.join(".code-arena/plans")).expect("plans");
    std::fs::create_dir_all(root.join(".code-arena/jobs")).expect("jobs");
    std::fs::write(
        root.join(".code-arena/plans/stream.md"),
        "---\ntitle: Stream the parser\n---\n\n- [x] 1. Read the parser\n- [/] 2. Write the reader\n- [ ] 3. Remove the old reader\n",
    )
    .expect("plan");
    let now = "2027-01-01T10:00:00Z";
    std::fs::write(
        root.join(format!(".code-arena/jobs/{id}.json")),
        json!({"version": 1, "id": id, "goal": "Make the parser stream", "status": "blocked",
               "plan": ".code-arena/plans/stream.md", "skills": skills, "createdAt": now, "updatedAt": now})
        .to_string(),
    )
    .expect("job");
}

#[tokio::test]
async fn the_page_lists_reads_edits_and_cancels_a_job_and_resumes_it_as_a_turn() {
    let (_k, mut page, _home, root, gateway) = start(|root| {
        std::fs::create_dir_all(root.join(".code-arena/skills/tagger")).expect("skill");
        std::fs::write(
            root.join(".code-arena/skills/tagger/SKILL.md"),
            "---\nname: tagger\ndescription: How to tag a release.\n---\nAlways tag with TAGGER-BODY-77 first.\n",
        )
        .expect("skill");
    })
    .await;
    write_job(&root, "j9", &["tagger"]);
    say(&mut page, json!({"type": "job_list"})).await;
    let list = until(&mut page, |v| v["type"] == "job_list").await;
    assert_eq!(list["jobs"][0]["id"], "j9");
    assert_eq!(list["jobs"][0]["steps"].as_array().map(Vec::len), Some(3), "{list}");
    assert_eq!(list["jobs"][0]["steps"][1]["status"], "doing");

    // The person edits a step's words and status: it is the plan's file that changes.
    say(
        &mut page,
        json!({"type": "job_step", "id": "j9", "number": 3, "title": "Remove the old reader too", "status": "blocked"}),
    )
    .await;
    let edited = until(&mut page, |v| v["type"] == "job_step").await;
    assert_eq!(edited["error"], Value::Null, "{edited}");
    assert_eq!(edited["job"]["steps"][2]["title"], "Remove the old reader too");
    assert_eq!(edited["job"]["steps"][2]["status"], "blocked");
    let file = std::fs::read_to_string(root.join(".code-arena/plans/stream.md")).expect("plan");
    assert!(file.contains("- [!] 3. Remove the old reader too"), "{file}");
    say(&mut page, json!({"type": "job_step", "id": "j9", "number": 9, "status": "done"})).await;
    assert!(until(&mut page, |v| v["type"] == "job_step").await["error"].is_string());

    // Resumed: the goal, the steps and the skill are in the turn, and the session now works on the job.
    say(&mut page, json!({"type": "job_resume", "id": "j9"})).await;
    let resumed = until(&mut page, |v| v["type"] == "job_resume").await;
    assert_eq!(resumed["error"], Value::Null, "{resumed}");
    let tasks = until(&mut page, |v| v["type"] == "tasks" && v["job"]["id"] == "j9").await;
    assert_eq!(tasks["job"]["steps"][0]["status"], "done", "{tasks}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    let requests = gateway.received_requests().await.expect("kept");
    let bodies: Vec<String> = requests.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect();
    for want in ["Make the parser stream", "Write the reader", "Remove the old reader too", "TAGGER-BODY-77"] {
        assert!(bodies.iter().any(|b| b.contains(want)), "{want} is in a request of the turn");
    }
    let raw = std::fs::read_to_string(root.join(".code-arena/jobs/j9.json")).expect("job");
    assert!(raw.contains("\"session\""), "the job names the session that works on it: {raw}");

    // The session works on the job now: a step changed on the page is the session's plan at once (not only the file's),
    // and stays the file's after another turn.
    let raw: Value = serde_json::from_str(&raw).expect("json");
    assert_eq!(raw["status"], "running", "taken up: it runs");
    say(&mut page, json!({"type": "job_step", "id": "j9", "number": 3, "status": "done", "title": "Remove the old reader for good"})).await;
    let live = until(&mut page, |v| v["type"] == "tasks" && v["plan"]["steps"][2]["status"] == "done").await;
    assert_eq!(live["plan"]["steps"][2]["title"], "Remove the old reader for good", "{live}");
    assert_eq!(live["job"]["steps"][2]["status"], "done");
    say(&mut page, json!({"type": "send", "text": "carry on"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let file = std::fs::read_to_string(root.join(".code-arena/plans/stream.md")).expect("plan");
    assert!(file.contains("- [x] 3. Remove the old reader for good"), "{file}");
    let beside: Vec<_> = std::fs::read_dir(root.join(".code-arena/plans")).expect("dir").flatten().collect();
    let names: Vec<String> = beside.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(beside.len(), 1, "the person's edit is not kept beside as .edited.md: {names:?}");

    say(&mut page, json!({"type": "job_cancel", "id": "j9", "why": "not needed"})).await;
    let cancelled = until(&mut page, |v| v["type"] == "job_cancel").await;
    assert_eq!(
        (cancelled["job"]["status"].as_str(), cancelled["job"]["note"].as_str()),
        (Some("cancelled"), Some("not needed"))
    );
    say(&mut page, json!({"type": "job_new", "goal": "Another job"})).await;
    let made = until(&mut page, |v| v["type"] == "job_new").await;
    assert_eq!(made["job"]["status"], "planned", "{made}");
}

#[tokio::test]
async fn a_skill_turned_off_in_the_page_is_listed_marked_and_left_out_of_what_the_model_reads() {
    let (k, mut page, home, root, gateway) = start(|root| {
        std::fs::create_dir_all(root.join(".code-arena/skills/tagger")).expect("skill");
        std::fs::write(
            root.join(".code-arena/skills/tagger/SKILL.md"),
            "---\nname: tagger\ndescription: How to tag a release, UNIQUE-TAGGER-WORDS.\n---\nTag it.\n",
        )
        .expect("skill");
    })
    .await;
    let listed = |v: &Value| -> Option<Value> {
        v["groups"]
            .as_array()?
            .iter()
            .flat_map(|g| g["skills"].as_array().cloned().unwrap_or_default())
            .find(|s| s["name"] == "tagger")
    };
    say(&mut page, json!({"type": "skills"})).await;
    let first = listed(&until(&mut page, |v| v["type"] == "skills").await).expect("listed");
    assert_eq!((&first["off"], &first["off_project"]), (&json!(false), &json!(false)));

    say(&mut page, json!({"type": "send", "text": "first"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let on = bodies_of(&gateway).await;
    assert!(on.iter().any(|b| b.contains("UNIQUE-TAGGER-WORDS")), "on: the model is told of it: {}", on.len());

    say(&mut page, json!({"type": "skill_off", "name": "tagger", "scope": "project", "off": true})).await;
    let off = until(&mut page, |v| v["type"] == "skill_off").await;
    assert_eq!((off["error"].clone(), off["changed"].clone()), (Value::Null, json!(true)), "{off}");
    let file = std::fs::read_to_string(root.join(".code-arena/skills-off.txt")).expect("the file `skill off` writes");
    assert_eq!(file.trim(), "tagger");
    say(&mut page, json!({"type": "skills"})).await;
    let now = listed(&until(&mut page, |v| v["type"] == "skills").await).expect("still listed, to turn on again");
    assert_eq!((&now["off"], &now["off_project"], &now["off_yours"]), (&json!(true), &json!(true), &json!(false)));

    // A session that begins now is not told of it (the one running keeps the note it began with, for its cache).
    drop(k);
    let (_k2, mut page2) = ide(home.path(), &root, &gateway.uri()).await;
    let before = bodies_of(&gateway).await.len();
    say(&mut page2, json!({"type": "send", "text": "again"})).await;
    until(&mut page2, |v| v["type"] == "turn_end").await;
    let after = bodies_of(&gateway).await;
    assert!(
        after.len() > before && after[before..].iter().all(|b| !b.contains("UNIQUE-TAGGER-WORDS")),
        "off: not told of it"
    );

    say(&mut page2, json!({"type": "skill_off", "name": "tagger", "scope": "project", "off": false})).await;
    assert_eq!(until(&mut page2, |v| v["type"] == "skill_off").await["changed"], json!(true));
    assert_eq!(std::fs::read_to_string(root.join(".code-arena/skills-off.txt")).expect("file").trim(), "");
    let mut page = page2;
    for bad in [json!({"name": "nope", "scope": "project"}), json!({"name": "tagger", "scope": "world"})] {
        let mut m = json!({"type": "skill_off", "off": true});
        m.as_object_mut().expect("o").extend(bad.as_object().expect("o").clone());
        say(&mut page, m).await;
        assert!(until(&mut page, |v| v["type"] == "skill_off").await["error"].is_string());
    }
}
