use super::*;
use ca_core::Secret;
use serde_json::json;
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let d = tempfile::tempdir().expect("temp");
    let (c, data, repo) = (d.path().join("config"), d.path().join("data"), d.path().join("repo"));
    std::fs::create_dir_all(repo.join(".git")).expect("repo");
    (d, c, data, repo)
}

#[tokio::test]
async fn with_arena_the_files_go_to_it_and_its_block_starts_the_session() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories/import"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"kept": 1, "skipped": 0})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/memories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "on": true, "note": "- The tests run with nextest.", "inNote": ["m1"],
            "memories": [{"id": "m1", "text": "The tests run with nextest.", "scope": "project", "kind": "howto", "pinned": false, "mine": true}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "m2", "text": "x", "scope": "person", "kind": "preference", "mine": true})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories/recall"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "note": "(Memories that may matter to this question; use them where they help:\n- Deploys go through the staging branch.)",
            "memories": [{"id": "m3", "text": "Deploys go through the staging branch.", "kind": "fact", "scope": "project", "score": 0.8}]
        })))
        .mount(&server)
        .await;
    let arena = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let m = Memory::new(Some(arena), &repo, &config, &data, None);
    m.files.add(true, "Answers in short sentences").expect("file");
    let said = std::sync::Mutex::new(Vec::new());
    let prompt = m.start(&|s| said.lock().expect("said").push(s)).await;
    assert!(prompt.contains("# Memory\n\n- The tests run with nextest."), "{prompt}");
    assert!(said.lock().expect("said")[0].contains("went to Arena"));
    assert!(m.files.read(true).is_empty(), "the file went to Arena");
    assert_eq!(m.remember(true, "Prefers tabs", "preference").await, Ok((true, "for every project, in Arena".into())));
    let note = m.recall("how do we deploy the app to staging", 1500).await.expect("found");
    assert!(note.contains("staging branch"));
    let reqs = server.received_requests().await.expect("requests");
    let recall = reqs.iter().find(|r| r.url.path().ends_with("/recall")).expect("recall");
    let body: serde_json::Value = serde_json::from_slice(&recall.body).expect("json");
    // What the block gave already is not given again.
    assert_eq!(body["besides"], json!(["m1"]));
    assert_eq!(m.listed().len(), 2);
}

#[tokio::test]
async fn an_arena_that_denies_memory_gets_nothing_kept_or_recalled() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/memories"))
        .respond_with(ResponseTemplate::new(403).set_body_json(
            json!({"status": "feature", "error": "Memory is not among what you may use: ask an admin."}),
        ))
        .mount(&server)
        .await;
    let arena = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let m = Memory::new(Some(arena), &repo, &config, &data, None);
    assert_eq!(m.start(&|_| {}).await, "");
    assert!(m.denied());
    assert_eq!(m.remember(false, "x", "fact").await, Err(DENIED.to_string()));
    assert!(m.recall("anything", 100).await.is_none());
    assert!(tools(Arc::new(m)).iter().all(|t| t.def().name != "remember"));
}

#[tokio::test]
async fn without_arena_the_files_and_what_arena_last_gave() {
    let (_d, config, data, repo) = dirs();
    let m = Memory::new(None, &repo, &config, &data, None);
    std::fs::create_dir_all(m.files.cache.parent().expect("dir")).expect("dir");
    std::fs::write(&m.files.cache, json!({"note": "- From Arena, last time."}).to_string()).expect("cache");
    assert_eq!(m.remember(false, "Build with make ci", "howto").await.map(|r| r.0), Ok(true));
    let prompt = m.start(&|_| {}).await;
    assert!(prompt.contains("- Build with make ci"));
    assert!(prompt.contains("# Memory (as Arena last gave it)\n\n- From Arena, last time."));
    assert!(m.recall("how do I build this project with make", 500).await.expect("found").contains("make ci"));
    // Given once: not again.
    assert!(m.recall("how do I build this project with make", 500).await.is_none());
    assert_eq!(m.forget(1).await, Ok("Build with make ci".into()));
    assert!(m.files.read(false).is_empty());
}

use std::sync::Arc;

#[tokio::test]
async fn remember_project_and_skill_save_write_in_the_repository() {
    let (_d, config, data, repo) = dirs();
    let m = Arc::new(Memory::new(None, &repo, &config, &data, None));
    let ws = ca_workspace::Workspace::open(&repo, &[]).expect("ws");
    let ctx = ca_tools::Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
    let all = tools(m.clone());
    let by = |n: &str| all.iter().find(|t| t.def().name == n).expect("tool").clone();
    let o = by("remember_project").run(json!({"section": "How to build", "text": "make ci"}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(
        std::fs::read_to_string(repo.join(".remember/MEMORY.md")).expect("kept").contains("## How to build\n\nmake ci")
    );
    let o = by("skill_save")
        .run(json!({"name": "cut-a-release", "description": "When a version is released", "instructions": "1. Date the CHANGELOG.\n2. Tag it.\n3. Push the tag."}), &ctx)
        .await;
    assert!(!o.is_error, "{}", o.text);
    let skill = std::fs::read_to_string(repo.join(".code-arena/skills/cut-a-release/SKILL.md")).expect("skill");
    assert!(skill.starts_with("---\nname: cut-a-release\ndescription: When a version is released\n"));
    let o = by("skill_save").run(json!({"name": "Bad Name", "description": "x", "instructions": "y"}), &ctx).await;
    assert!(o.is_error);
    // No Arena: the person's skills are not there to keep in.
    let o = by("skill_save")
        .run(json!({"name": "mine", "scope": "person", "description": "x", "instructions": "a long enough set of steps to be a skill"}), &ctx)
        .await;
    assert!(o.is_error && o.text.contains("not signed in"));
}

fn client(server: &MockServer) -> ArenaClient {
    ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client")
}

fn listed_body(note: &str) -> serde_json::Value {
    json!({"on": true, "note": note, "inNote": ["m1"],
        "memories": [{"id": "m1", "text": "Fresh fact.", "scope": "project", "kind": "fact", "pinned": false, "mine": true}]})
}

fn old_cache(m: &Memory) {
    local::Cache {
        note: Some("- Old note.".into()),
        in_note: vec!["m0".into()],
        memories: vec![am::Memory {
            id: "m0".into(),
            text: "Old fact.".into(),
            scope: "project".into(),
            kind: "fact".into(),
            project: None,
            pinned: false,
            mine: true,
        }],
    }
    .write(&m.files.cache);
}

async fn arena_answering_late(server: &MockServer, get_delay: Duration, import_delay: Duration) {
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories/import"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"kept": 1, "skipped": 0})).set_delay(import_delay),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/memories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed_body("- Fresh note.")).set_delay(get_delay))
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_slow_arena_does_not_hold_the_start_and_its_answer_is_kept_for_the_next() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    // The import takes longer than the start waits, the memories a little longer: the 10 s of a dead Arena, scaled.
    arena_answering_late(&server, Duration::from_millis(3_000), Duration::from_secs(10)).await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    old_cache(&m);
    m.files.add(false, "Kept on this machine").expect("file");
    let said = std::sync::Mutex::new(Vec::new());
    let t = Instant::now();
    let prompt = m.start(&|s| said.lock().expect("said").push(s)).await;
    assert!(t.elapsed() < Duration::from_millis(2_500), "{:?}", t.elapsed());
    assert!(prompt.contains("# Memory (as Arena last gave it)\n\n- Old note.\n"), "{prompt}");
    assert!(prompt.contains("- Kept on this machine"), "the local files are in the block at once");
    assert_eq!(*said.lock().expect("said"), vec![CACHED.to_string()]);
    assert!(!m.online());
    assert_eq!(m.listed().iter().map(|l| l.2.clone()).collect::<Vec<_>>(), vec!["Old fact.", "Kept on this machine"]);
    // The import was not finished: the file stays where it was.
    assert!(m.files.project.exists() && !m.files.project.with_extension("md.imported").exists());
    // The fetch goes on by itself and keeps its answer.
    for _ in 0..40 {
        if local::Cache::read(&m.files.cache).note.as_deref() == Some("- Fresh note.") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let cache = local::Cache::read(&m.files.cache);
    assert_eq!(cache.note.as_deref(), Some("- Fresh note."));
    assert_eq!(cache.memories[0].id, "m1");
    // And this session's memory is Arena's from then on.
    assert!(m.online());
    assert_eq!(m.listed()[0].2, "Fresh fact.");
}

#[tokio::test]
async fn an_arena_that_answers_in_time_gives_its_note_not_the_cached_one() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    arena_answering_late(&server, Duration::from_millis(100), Duration::from_millis(50)).await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    old_cache(&m);
    let said = std::sync::Mutex::new(Vec::new());
    let prompt = m.start(&|s| said.lock().expect("said").push(s)).await;
    assert_eq!(prompt, format!("\n# Memory\n\n- Fresh note.\n\n{MORE}\n"));
    assert!(said.lock().expect("said").is_empty());
    assert!(m.online());
}

#[tokio::test]
async fn no_cache_and_no_arena_starts_with_the_local_files_within_the_limit() {
    let (_d, config, data, repo) = dirs();
    // Nothing listens there: the connection is refused.
    let arena = ArenaClient::new("http://127.0.0.1:9", Some(Secret::new("sk-test")), None).expect("client");
    let m = Memory::new(Some(arena), &repo, &config, &data, None);
    m.files.add(true, "Answers in short sentences").expect("file");
    let said = std::sync::Mutex::new(Vec::new());
    let t = Instant::now();
    let prompt = m.start(&|s| said.lock().expect("said").push(s)).await;
    assert!(t.elapsed() < Duration::from_millis(2_500));
    assert_eq!(prompt, "\n# What you remember about the person (every project)\n\n- Answers in short sentences\n");
    assert!(said.lock().expect("said").is_empty(), "no cache was used, so it is not said");
}

#[tokio::test]
async fn a_message_too_short_to_ask_anything_costs_no_request_and_a_slow_arena_costs_1_5_s() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    arena_answering_late(&server, Duration::ZERO, Duration::ZERO).await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories/recall"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "note": "(Memories that may matter to this question; use them where they help:\n- Tabs, not spaces.)",
            "memories": [{"id": "m9", "text": "Tabs, not spaces."}]
        })).set_delay(Duration::from_secs(3)))
        .mount(&server)
        .await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    m.start(&|_| {}).await;
    let recalls = || async {
        server.received_requests().await.expect("requests").iter().filter(|r| r.url.path().ends_with("/recall")).count()
    };
    for q in ["yes, continue", "yes", "continue", "run the tests", "ok"] {
        assert_eq!(m.recall(q, 1500).await, None, "{q}");
    }
    assert_eq!(recalls().await, 0);
    // A question: Arena is asked, and is waited for 1.5 s.
    let t = Instant::now();
    let (found, took) = m.recall_timed("why does the parser fail on tab characters", 1500).await;
    assert_eq!(found, None);
    assert!(
        t.elapsed() >= Duration::from_millis(1_400) && t.elapsed() < Duration::from_millis(1_700),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(m.last_recall_took(), Some(took));
    assert_eq!(recalls().await, 1);
    // The model's own tool waits longer.
    let t = Instant::now();
    let body = m.recall_for_tool("tabs", 6000).await.expect("found");
    assert_eq!(body, "- Tabs, not spaces.");
    assert!(t.elapsed() > Duration::from_millis(2_500) && t.elapsed() < Duration::from_secs(5));
    assert_eq!(recalls().await, 2);
}

#[tokio::test]
async fn an_empty_memory_is_not_asked_for_what_it_cannot_have() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/memories"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"on": true, "note": null, "inNote": [], "memories": []})),
        )
        .mount(&server)
        .await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    m.start(&|_| {}).await;
    assert!(m.online());
    assert_eq!(m.recall("why does the parser fail on tab characters", 1500).await, None);
    assert!(server.received_requests().await.expect("requests").iter().all(|r| !r.url.path().ends_with("/recall")));
    // The local search still runs.
    m.files.add(false, "The parser fails on tab characters in headers").expect("file");
    let found = m.recall("why does the parser fail on tab characters", 1500).await.expect("found");
    assert!(found.contains("The parser fails on tab characters"), "{found}");
}

#[test]
fn two_letter_words_count_and_the_words_around_them_do_not() {
    let w = local::words("the db is on the ui, so we use it");
    let mut w: Vec<_> = w.into_iter().collect();
    w.sort();
    assert_eq!(w, vec!["db", "ui"]);
    assert!(worth_asking("fix src/main.rs please"));
    assert!(worth_asking("what does parse_line do"));
    assert!(worth_asking("why is getUser slow"));
    assert!(!worth_asking("yes, continue"));
    assert!(!worth_asking("Run the tests."));
    let d = tempfile::tempdir().expect("temp");
    let f = local::Files::new(&d.path().join("c"), &d.path().join("d"), None, &d.path().join("r"));
    f.add(false, "The db is Postgres 16").expect("add");
    assert_eq!(f.find("db", &[], 5), vec!["The db is Postgres 16"]);
}

fn remember_dir(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().expect("temp");
    let folder = d.path().join(".remember");
    for (name, text) in files {
        std::fs::create_dir_all(folder.join(name).parent().expect("parent")).expect("dir");
        std::fs::write(folder.join(name), text).expect("file");
    }
    (d, folder)
}

#[test]
fn sections_of_remember_are_found_ranked_and_current() {
    let (_d, folder) = remember_dir(&[
        (
            "build.md",
            "# Build\n\n## Deployment\n\nRun make deploy-staging, then promote it to production.\n\n## Tests\n\nUse cargo nextest.\n",
        ),
        ("ci.md", "# CI\n\n## Pipeline\n\nThe pipeline runs tests and deploys on tag.\n"),
        ("MEMORY.md", "# Project memory\n\n## Deploys\n\nNever on Friday.\n"),
    ]);
    let found = local::search_sections(&folder, true, "how do we deploy", &[], 3);
    assert!(found[0].starts_with(".remember/build.md § Deployment: Run make deploy-staging"), "{found:?}");
    // MEMORY.md is skipped while the prompt holds it whole.
    assert!(local::search_sections(&folder, true, "never friday", &[], 3).is_empty());
    assert_eq!(local::search_sections(&folder, false, "never friday", &[], 3).len(), 1);
    // The section with both terms before the one with a single term.
    let found = local::search_sections(&folder, false, "tests deploys tag", &[], 3);
    assert!(found[0].starts_with(".remember/ci.md § Pipeline"), "{found:?}");
    // The snippet is at most 400 characters, label included.
    std::fs::write(folder.join("long.md"), format!("# Long\n\n## Deployment\n\n{}\n", "deploy ".repeat(200)))
        .expect("w");
    let found = local::search_sections(&folder, false, "deployment", &[], 3);
    assert!(found.iter().all(|f| f.chars().count() <= local::SNIPPET_CHARS), "{found:?}");
    assert!(found.iter().any(|f| f.ends_with('…')));
    // A section replaced is found with its new words, and not given twice unless it changed.
    let first = local::search_sections(&folder, false, "how do we deploy", &[], 1);
    assert!(local::search_sections(&folder, false, "how do we deploy", &first, 1)[0] != first[0]);
    let kept = project::keep(
        &std::fs::read_to_string(folder.join("build.md")).expect("r"),
        "build.md",
        "Deployment",
        "Deploys go through argo now.",
        true,
    );
    std::fs::write(folder.join("build.md"), kept).expect("w");
    let now = local::search_sections(&folder, false, "how do we deploy", &first, 1);
    assert!(now[0].contains("argo"), "{now:?}");
}

#[test]
fn light_stemming_joins_the_forms_of_a_word() {
    for (a, b) in [
        ("tests", "test"),
        ("deployment", "deploy"),
        ("deploys", "deploy"),
        ("running", "run"),
        ("files", "file"),
        ("quickly", "quick"),
    ] {
        assert_eq!(local::stem(a), local::stem(b), "{a} {b}");
    }
    assert_eq!(local::stem("use"), "use");
    assert_eq!(local::stem("db"), "db");
}

#[tokio::test]
async fn recall_brings_sections_of_remember_within_the_budget_and_not_twice() {
    let (_d, config, data, repo) = dirs();
    std::fs::create_dir_all(repo.join(".remember")).expect("dir");
    std::fs::write(
        repo.join(".remember/build.md"),
        "# Build\n\n## Deployment\n\nRun make deploy-staging, then promote.\n",
    )
    .expect("w");
    let m = Memory::new(None, &repo, &config, &data, None);
    let note = m.recall("how do we deploy it to staging now", 1500).await.expect("found");
    assert_eq!(
        note,
        format!("{SECTIONS_HEADING}\n- .remember/build.md § Deployment: Run make deploy-staging, then promote.)")
    );
    assert!(m.recall("how do we deploy it to staging now", 1500).await.is_none());
    // memory.project off: it is not read.
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_project_memory(false);
    assert!(m.recall("how do we deploy it to staging now", 1500).await.is_none());
    // A budget too small for a snippet gives none.
    let m = Memory::new(None, &repo, &config, &data, None);
    assert!(m.recall("how do we deploy it to staging now", 150).await.is_none());
}

#[test]
fn the_prompts_memory_is_cut_on_a_line_and_arenas_note_is_capped() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::create_dir_all(d.path().join(FOLDER_FOR_TEST)).expect("mkdir");
    let line = "- a fact that takes up some room in the index, 49b.\n";
    let big = format!("# Project memory\n\n{}", line.repeat(40_000 / line.len()));
    assert!(big.len() > 39_000);
    std::fs::write(d.path().join(FOLDER_FOR_TEST).join(project::MAIN), &big).expect("w");
    let p = project::for_prompt(d.path());
    let head = p.split("as this session started\n\n").nth(1).expect("section");
    let (kept, pointer) = head.split_once("\n\n[…").expect("pointer");
    assert!(kept.len() <= project::PROMPT_CHARS && kept.len() > project::PROMPT_CHARS - line.len());
    assert!(kept.ends_with("49b."), "cut on a line");
    assert!(
        pointer.starts_with(" MEMORY.md goes on (") && pointer.contains("read_file .remember/MEMORY.md for the rest")
    );
    // Arena's note.
    let note = "x".repeat(20_000);
    let c = capped(&note);
    assert!(
        c.starts_with(&"x".repeat(4_000)) && c[4_000..].starts_with("\n[… Arena's note goes on (20000 characters)")
    );
    assert_eq!(capped("short"), "short");
    let lines = "- a line of the note\n".repeat(1_000);
    assert!(capped(&lines).split("\n[…").next().expect("cut").ends_with("note"));
}

const FOLDER_FOR_TEST: &str = ".remember";

#[test]
fn the_prompts_text_is_pinned() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::create_dir_all(d.path().join(".remember")).expect("mkdir");
    std::fs::write(d.path().join(".remember/MEMORY.md"), "# Project memory\n\n## How to build\n\nmake ci\n")
        .expect("w");
    assert_eq!(
        project::for_prompt(d.path()),
        "\n# Project memory (.remember/)\n\nThis project keeps its long memory in .remember/, in the repository; MEMORY.md is read at every session's start. Keep it current with remember_project as you work: how to build, test and run, conventions, decisions and why, where the work stands, lessons (what the person corrected). MEMORY.md is a short index: details go in topic files (.remember/<topic>.md). Facts, not a diary; replace what is out of date (replace: true). Never secrets.\n\n## .remember/MEMORY.md, as this session started\n\n# Project memory\n\n## How to build\n\nmake ci\n"
    );
}

#[test]
fn two_hundred_kilobytes_of_remember_are_searched_quickly() {
    let (_d, folder) = remember_dir(&[]);
    std::fs::create_dir_all(&folder).expect("dir");
    for f in 0..11 {
        let mut text = format!("# Notes {f}\n");
        for s in 0..120 {
            text.push_str(&format!("\n## Section {s}\n\nThe service handles requests, retries failed jobs, and logs the outcome to the journal under key {s}.\nIt keeps connections open between runs of the scheduler for a while.\n"));
        }
        std::fs::write(folder.join(format!("n{f}.md")), text).expect("w");
    }
    std::fs::write(folder.join("n4.md"), "# Needle\n\n## Deployment\n\nShip with make deploy-staging.\n").expect("w");
    let total: u64 =
        std::fs::read_dir(&folder).expect("dir").flatten().map(|e| e.metadata().map(|m| m.len()).unwrap_or(0)).sum();
    assert!(total > 200_000, "{total}");
    let t = Instant::now();
    let found = local::search_sections(&folder, false, "how do we deploy", &[], 3);
    let took = t.elapsed();
    assert!(found[0].contains("make deploy-staging"), "{found:?}");
    assert!(took < Duration::from_millis(50), "{took:?}");
}

#[tokio::test]
async fn a_write_arena_refuses_is_kept_on_this_machine_and_goes_to_arena_at_the_next_start() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    arena_answering_late(&server, Duration::ZERO, Duration::ZERO).await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories"))
        .respond_with(ResponseTemplate::new(500).set_body_string("down"))
        .mount(&server)
        .await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    m.start(&|_| {}).await;
    let r = m.remember(false, "Deploys go through argo", "fact").await.expect("kept, not lost");
    assert!(r.0 && r.1.contains("on this machine: Arena did not take it"), "{r:?}");
    assert_eq!(m.files.read(false), vec!["Deploys go through argo"]);
    // /memory shows it with Arena's.
    assert_eq!(m.listed().last().map(|l| l.2.clone()), Some("Deploys go through argo".to_string()));
    // Next start, Arena up: it goes.
    let again = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    let said = std::sync::Mutex::new(Vec::new());
    again.start(&|s| said.lock().expect("said").push(s)).await;
    let reqs = server.received_requests().await.expect("requests");
    let import = reqs.iter().find(|r| r.url.path().ends_with("/import")).expect("import");
    assert!(String::from_utf8_lossy(&import.body).contains("Deploys go through argo"));
    assert!(again.files.read(false).is_empty());
    assert!(said.lock().expect("said")[0].contains("went to Arena"));
}

#[tokio::test]
async fn a_denied_write_is_still_denied_and_not_kept() {
    let (_d, config, data, repo) = dirs();
    let server = MockServer::start().await;
    arena_answering_late(&server, Duration::ZERO, Duration::ZERO).await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"status": "feature", "error": "no"})))
        .mount(&server)
        .await;
    let m = Memory::new(Some(client(&server)), &repo, &config, &data, None);
    m.start(&|_| {}).await;
    assert_eq!(m.remember(false, "x y z", "fact").await, Err(DENIED.to_string()));
    assert!(m.denied() && m.files.read(false).is_empty());
}

#[tokio::test]
async fn without_arena_at_the_start_the_cached_list_is_listed_and_forgotten_from_the_cache() {
    let (_d, config, data, repo) = dirs();
    let arena = ArenaClient::new("http://127.0.0.1:9", Some(Secret::new("sk-test")), None).expect("client");
    let m = Memory::new(Some(arena), &repo, &config, &data, None);
    old_cache(&m);
    m.files.add(false, "Local one").expect("file");
    m.start(&|_| {}).await;
    assert!(!m.online());
    let l = m.listed();
    assert_eq!(
        l.iter().map(|x| (x.0.clone(), x.2.clone())).collect::<Vec<_>>(),
        vec![(Some("m0".into()), "Old fact.".into()), (None, "Local one".into())]
    );
    assert_eq!(
        m.items()[0],
        Item { text: "Old fact.".into(), scope: "project".into(), kind: "fact".into(), pinned: false, own: true }
    );
    assert_eq!(m.forget(1).await, Ok("Old fact.".into()));
    assert_eq!(m.listed().len(), 1);
    assert!(local::Cache::read(&m.files.cache).memories.is_empty());
    assert_eq!(m.forget(1).await, Ok("Local one".into()));
}
