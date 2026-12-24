//! A skill with `context: fork` runs in a sub-agent, whether the model loads it or the person types `/NAME`: only its
//! report comes back, and what the skill says of its agent, its model and its tools holds.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use ca_agent::library::{Source, load, skill_tool_recording};
use ca_agent::policy::Mode;
use ca_agent::skill_record::SkillRecord;
use ca_agent::task::{Crew, TaskTool};
use ca_agent::{Agent, Window};
use common::{Quiet, call, say};
use serde_json::{Value, json};
use wiremock::MockServer;

fn skill(dir: &Path, name: &str, keys: &str, body: &str) {
    let at = dir.join("skills").join(name);
    std::fs::create_dir_all(&at).expect("mkdir");
    std::fs::write(at.join("SKILL.md"), format!("---\nname: {name}\ndescription: Does {name}\n{keys}---\n{body}\n"))
        .expect("write");
}

/// An agent with the skills under `dir`, a crew of its own tools (with `task`, unless told otherwise), and its record.
fn session(server: &MockServer, dir: &Path, with_task: bool) -> (Agent, SkillRecord) {
    let record = SkillRecord::counting_in(dir);
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(server, dir, common::shell_tools(), window, Mode::Yolo, "system");
    a.skill_record = Some(record.clone());
    crewed(&mut a, &record, dir, with_task);
    (a, record)
}

/// Gives the agent its skill tool (and `task`), and a crew as the agent is now.
fn crewed(a: &mut Agent, record: &SkillRecord, dir: &Path, with_task: bool) {
    let sources = vec![Source { label: "yours".into(), dir: dir.to_path_buf() }];
    let crew: Arc<Mutex<Option<Crew>>> = Arc::default();
    let tasks = Arc::new(TaskTool::new(crew.clone()));
    a.tools.push(skill_tool_recording(sources.clone(), record.clone(), tasks.clone()));
    if with_task {
        a.tools.push(tasks);
    }
    *crew.lock().expect("crew") = Some(Crew {
        gateway: a.gateway.clone(),
        model: a.model.clone(),
        thinking: a.thinking.clone(),
        ctx: a.ctx.clone(),
        policy: a.policy.clone(),
        approver: a.approver.clone(),
        system: a.system.clone(),
        tools: a.tools.clone(),
        deferred: vec![],
        library: Arc::new(load(&sources)),
        sources,
        hooks: a.hooks.clone(),
        window: a.window.clone(),
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    });
}

/// `/NAME words` as every face makes it a message.
fn typed(dir: &Path, record: &SkillRecord, line: &str) -> String {
    load(&[Source { label: "yours".into(), dir: dir.to_path_buf() }]).slash_recorded(line, record, 1).expect("a skill")
}

fn tools_of(request: &Value) -> Vec<String> {
    let tools = request["tools"].as_array().cloned().unwrap_or_default();
    let mut names: Vec<String> =
        tools.iter().filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect();
    names.sort();
    names
}

fn last(request: &Value) -> &str {
    request["messages"].as_array().and_then(|m| m.last()).and_then(|m| m["content"].as_str()).unwrap_or_default()
}

#[tokio::test]
async fn the_models_call_runs_the_skill_apart_and_only_its_report_comes_back() {
    let answers = vec![
        call(1, "skill", json!({"name": "audit", "args": "the cart"})),
        call(2, "read_file", json!({"path": "a.txt"})),
        say("REPORT: the cart is sound."),
        say("It is sound."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("a.txt"), "one\n").expect("write");
    let keys = "context: fork\nmodel: small\nallowed-tools: [read_file, grep, teleport]\n";
    skill(d.path(), "audit", keys, "SECRET-STEPS of $ARGUMENTS.");
    let (mut a, record) = session(&server, d.path(), true);
    let out = a.turn("audit it", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "It is sound.");
    let asked = common::all_requests(&seen);
    assert_eq!(asked[1]["model"], "small", "the skill's model");
    assert_eq!(asked[3]["model"], "m", "and the session's own after it");
    assert_eq!(tools_of(&asked[1]), ["grep", "read_file"], "narrowed, and none it does not have");
    assert!(last(&asked[1]).contains("SECRET-STEPS of the cart."), "{}", asked[1]);
    assert!(last(&asked[3]).contains("REPORT: the cart is sound."), "{}", asked[3]);
    assert!(!asked[3].to_string().contains("SECRET-STEPS"), "its instructions stay out of the session");
    assert!(record.list().is_empty(), "nothing to carry past a compaction");
    let usage = ca_agent::skill_record::read_usage(&ca_agent::skill_record::usage_path(d.path()));
    assert_eq!(usage["audit"].count, 1, "a use of it is counted all the same");
}

#[tokio::test]
async fn a_typed_name_begins_the_turn_with_the_sub_agent_even_where_the_model_may_not_choose_the_skill() {
    let answers =
        vec![say("REPORT: looked."), say("Looked at."), call(1, "skill", json!({"name": "look"})), say("I cannot.")];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    let keys = "context: fork\nagent: explore\ndisable-model-invocation: true\n";
    skill(d.path(), "look", keys, "SECRET-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    let text = typed(d.path(), &record, "/look at \"it\"");
    assert!(text.starts_with("Use the skill look: ") && !text.contains("SECRET-STEPS"), "{text}");
    let out = a.turn(&text, &mut Quiet).await.expect("turn");
    assert_eq!((out.answer.as_str(), out.tool_calls), ("Looked at.", 1));
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 2, "no request before the sub-agent's");
    assert!(asked[0]["messages"][0]["content"].as_str().is_some_and(|s| s.contains("read-only explorer")));
    assert!(last(&asked[0]).contains("SECRET-STEPS.") && last(&asked[0]).contains("The request: at \"it\""));
    let kept = asked[1]["messages"].as_array().expect("messages");
    let call = &kept[kept.len() - 2]["tool_calls"][0];
    assert_eq!(call["function"]["name"], "skill");
    assert_eq!(kept[kept.len() - 1]["tool_call_id"], call["id"], "a call and its result, as any other");
    assert!(last(&asked[1]).contains("REPORT: looked."));
    // Its word was for that once: the model may still not choose it.
    a.turn("again", &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert!(last(&asked[3]).contains("is for the person to start"), "{}", last(&asked[3]));
}

#[tokio::test]
async fn where_no_sub_agent_can_be_started_the_skill_is_followed_inline() {
    // `task` turned off: the call gives the instructions.
    let (server, seen) = common::model(vec![say("Done."), say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "audit", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), false);
    a.turn(&typed(d.path(), &record, "/audit"), &mut Quiet).await.expect("turn");
    assert!(last(&common::all_requests(&seen)[0]).contains("THE-STEPS."));
    assert_eq!(record.list().len(), 1, "they are in the session, and kept as any skill's");
    // No skill tool at all: the message has them.
    a.tools.retain(|t| t.def().name != "skill");
    std::fs::write(d.path().join("cart.txt"), "FILE-WORDS\n").expect("write");
    a.turn(&typed(d.path(), &record, "/audit @cart.txt"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    let said = last(&asked[1]);
    assert!(said.starts_with("Use the skill audit: follow its instructions below"), "{said}");
    assert!(said.contains("FILE-WORDS"), "a file named first after it goes with it, as with any skill: {said}");
}

#[tokio::test]
async fn a_rule_that_refuses_sub_agents_is_not_got_round_by_a_skill() {
    let (server, seen) = common::model(vec![say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "audit", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    let rules = ca_agent::policy::Rules::from_setting(&json!({"deny": ["task"]}));
    a.policy = ca_agent::policy::Policy::new(Mode::Yolo, rules);
    a.tools.retain(|t| t.def().name != "skill" && t.def().name != "task");
    crewed(&mut a, &record, d.path(), true);
    a.turn(&typed(d.path(), &record, "/audit"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 1, "no sub-agent's request");
    assert!(last(&asked[0]).contains("THE-STEPS."), "followed inline: {}", last(&asked[0]));
}

#[tokio::test]
async fn a_run_whose_tool_list_leaves_the_skill_tool_out_has_the_instructions_in_the_message() {
    let (server, seen) = common::model(vec![say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "audit", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    a.policy.limit_tools(vec!["read_file".into()]);
    let out = a.turn(&typed(d.path(), &record, "/audit"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!((asked.len(), out.tool_calls), (1, 0), "no call that is refused");
    assert!(last(&asked[0]).contains("THE-STEPS."), "{}", last(&asked[0]));
    let kept = record.list();
    assert_eq!((kept.len(), kept[0].body.as_str()), (1, "THE-STEPS."), "carried past a compaction as any skill");
}

#[tokio::test]
async fn a_message_that_got_no_turn_leaves_no_ask_and_sent_again_runs_its_skill_once() {
    let answers = vec![say("REPORT."), say("Done."), call(1, "skill", json!({"name": "look"})), say("I cannot.")];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "look", "context: fork\ndisable-model-invocation: true\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    // A hook stopped the first: only its words were made.
    let blocked = typed(d.path(), &record, "/look it");
    let text = typed(d.path(), &record, "/look it");
    assert_eq!(blocked, text);
    let out = a.turn(&text, &mut Quiet).await.expect("turn");
    assert_eq!((out.tool_calls, common::all_requests(&seen).len()), (1, 2), "one call of it");
    typed(d.path(), &record, "/look there");
    a.turn("something else", &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert!(last(&asked[3]).contains("is for the person to start"), "{}", last(&asked[3]));
}

#[tokio::test]
async fn a_message_asked_again_runs_its_skill_again() {
    let (server, seen) = common::model(vec![say("R1."), say("Done."), say("R2."), say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "look", "context: fork\ndisable-model-invocation: true\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    let text = typed(d.path(), &record, "/look at \"it\"");
    a.turn(&text, &mut Quiet).await.expect("turn");
    // As it was kept, with what an answer asked for shorter puts after it.
    let again = format!("{text}\n\n(Shorter than before.)");
    load(&[Source { label: "yours".into(), dir: d.path().to_path_buf() }]).ask_again(&again, &record);
    a.turn(&again, &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 4);
    assert!(last(&asked[2]).contains("THE-STEPS.") && last(&asked[2]).ends_with("The request: at \"it\""));
    assert!(last(&asked[3]).contains("R2."), "{}", last(&asked[3]));
}

#[tokio::test]
async fn a_path_that_climbs_out_of_a_tools_pattern_is_refused() {
    let answers = vec![
        call(1, "read_file", json!({"path": "src/a.txt"})),
        call(2, "read_file", json!({"path": "src/../b.txt"})),
        say("REPORT."),
        say("Done."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    std::fs::create_dir(d.path().join("src")).expect("mkdir");
    std::fs::write(d.path().join("src/a.txt"), "INSIDE\n").expect("write");
    std::fs::write(d.path().join("b.txt"), "OUTSIDE\n").expect("write");
    skill(d.path(), "look", "context: fork\nallowed-tools: read_file(src/*)\n", "Look.");
    let (mut a, record) = session(&server, d.path(), true);
    a.turn(&typed(d.path(), &record, "/look"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert!(last(&asked[1]).contains("INSIDE"), "{}", last(&asked[1]));
    assert!(last(&asked[2]).contains("allows only read_file(src/*)"), "{}", last(&asked[2]));
}

#[tokio::test]
async fn inside_a_sub_agent_a_forked_skill_is_followed_inline() {
    let answers = vec![
        call(1, "task", json!({"description": "look", "prompt": "Look."})),
        call(2, "skill", json!({"name": "audit"})),
        say("REPORT."),
        say("Done."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "audit", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    a.turn("look", &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 4, "no third agent");
    assert!(last(&asked[2]).contains("THE-STEPS."), "{}", last(&asked[2]));
    assert!(record.list().is_empty(), "nor does the session keep what its sub-agent read");
}

#[tokio::test]
async fn a_tool_named_with_a_pattern_is_held_to_it_in_every_mode() {
    let answers = vec![
        call(1, "run_shell", json!({"command": "git --version"})),
        call(2, "run_shell", json!({"command": "git --version && echo more"})),
        say("REPORT."),
        say("Done."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "log", "context: fork\nallowed-tools: run_shell(git *)\n", "Read the log.");
    let (mut a, record) = session(&server, d.path(), true);
    a.turn(&typed(d.path(), &record, "/log"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(tools_of(&asked[0]), ["run_shell"]);
    assert!(last(&asked[1]).contains("git version"), "{}", last(&asked[1]));
    assert!(last(&asked[2]).contains("the skill log allows only run_shell(git *)"), "{}", last(&asked[2]));
}

#[tokio::test]
async fn a_skill_whose_tools_or_agent_are_not_there_says_so_and_runs_nothing() {
    let (server, seen) = common::model(vec![say("Told."), say("Told.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "far", "context: fork\nallowed-tools: [Teleport]\n", "Go.");
    skill(d.path(), "lost", "context: fork\nagent: nobody\n", "Go.");
    let (mut a, record) = session(&server, d.path(), true);
    a.turn(&typed(d.path(), &record, "/far"), &mut Quiet).await.expect("turn");
    a.turn(&typed(d.path(), &record, "/lost"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 2, "no sub-agent's request");
    assert!(last(&asked[0]).contains("none of its allowed-tools (Teleport)"), "{}", last(&asked[0]));
    assert!(last(&asked[1]).contains("There is no sub-agent nobody"), "{}", last(&asked[1]));
}

/// The words of a request's last message, and how many pictures it has.
fn last_with_pictures(request: &Value) -> (String, usize) {
    let content = &request["messages"].as_array().and_then(|m| m.last()).expect("a message")["content"];
    let Some(parts) = content.as_array() else { return (content.as_str().unwrap_or_default().into(), 0) };
    let words = parts.iter().filter_map(|p| p["text"].as_str()).collect();
    (words, parts.iter().filter(|p| p["image_url"].is_object()).count())
}

#[tokio::test]
async fn what_a_typed_message_names_goes_to_the_skills_sub_agent_too_and_once_when_asked_again() {
    let (server, seen) = common::model(vec![say("R1."), say("Done."), say("R2."), say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), b"\x89PNG\r\n\x1a\nx").expect("write");
    std::fs::write(d.path().join("my notes.md"), "NOTE-WORDS\n").expect("write");
    skill(d.path(), "look", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    // The first is at the very start of the call's arguments, the second has quotes of its own.
    let text = typed(d.path(), &record, "/look @shot.png beside @\"my notes.md\"");
    a.turn(&text, &mut Quiet).await.expect("turn");
    let kept = a.history[0].clone();
    // Asked again, as a face does it: the words the model read, their pictures, and what was typed.
    a.history.clear();
    load(&[Source { label: "yours".into(), dir: d.path().to_path_buf() }]).ask_again(&kept.content, &record);
    a.attached.images = kept.images.clone();
    a.persons_part = Some("/look @shot.png beside @\"my notes.md\"".into());
    a.turn(&kept.content, &mut Quiet).await.expect("turn");
    assert_eq!(a.history[0], kept, "nothing is sent twice");
    let asked = common::all_requests(&seen);
    assert_eq!(asked.len(), 4);
    for n in [0, 2] {
        let (words, pictures) = last_with_pictures(&asked[n]);
        assert_eq!(pictures, 1, "{words}");
        assert!(words.starts_with("THE-STEPS.") && words.matches("NOTE-WORDS").count() == 1, "{words}");
    }
}

#[tokio::test]
async fn a_message_sent_while_a_typed_skill_runs_is_read_by_the_first_request_after_it() {
    let (server, seen) = common::model(vec![say("REPORT."), say("Done.")], "").await;
    let d = tempfile::tempdir().expect("temp");
    skill(d.path(), "look", "context: fork\n", "THE-STEPS.");
    let (mut a, record) = session(&server, d.path(), true);
    a.inbox = Some(Arc::new(Mutex::new(vec!["only the summary, please".into()])));
    a.turn(&typed(d.path(), &record, "/look"), &mut Quiet).await.expect("turn");
    let asked = common::all_requests(&seen);
    assert_eq!(last(&asked[1]), "only the summary, please");
}

#[tokio::test]
async fn a_typed_skill_is_done_by_the_helpers_model_and_a_picture_is_shown_only_where_that_one_sees() {
    for sees in [true, false] {
        let (server, seen) = common::model(vec![say("R."), say("Done.")], "").await;
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("shot.png"), b"\x89PNG\r\n\x1a\nx").expect("write");
        skill(d.path(), "look", "context: fork\n", "THE-STEPS.");
        let (mut a, record) = session(&server, d.path(), true);
        a.gateway.router =
            ca_llm::route::Router::parse(&serde_json::json!({"subagent": {"model": "helper"}})).expect("routes");
        a.gateway.with_levels(vec![ca_llm::ModelInfo { id: "helper".into(), vision: sees, ..Default::default() }]);
        // The crew is made again, with those routes.
        a.tools = common::shell_tools();
        crewed(&mut a, &record, d.path(), true);
        let text = typed(d.path(), &record, "/look @shot.png");
        a.turn(&text, &mut Quiet).await.expect("turn");
        let asked = common::all_requests(&seen);
        assert_eq!(asked[0]["model"], "helper");
        assert_ne!(asked[1]["model"], "helper", "the turn goes on with the session's");
        let (words, pictures) = last_with_pictures(&asked[0]);
        assert_eq!((pictures == 1, words.contains("cannot see pictures")), (sees, !sees), "{words}");
    }
}
