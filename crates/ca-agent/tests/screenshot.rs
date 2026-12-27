//! A picture of the person's screen: taken only on their word, or by a rule of their own, and shown to the model. The
//! desktop is a stand-in, whose one program gives a file of the test's.
#![cfg(target_os = "linux")]

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::Window;
use ca_agent::policy::{Answer, Approver, Mode, Question, Rules};
use ca_tools::Tool;
use ca_tools::browser::fake::PNG;
use ca_tools::screen::{Here, Screenshot};
use common::{Quiet, agent, call, file_tools, main_requests, model, say};
use serde_json::{Value, json};

/// A person who answers this each time, and what they were asked.
struct Person {
    says: Option<Answer>,
    asked: Mutex<Vec<(String, String, Option<String>)>>,
}

impl Person {
    fn new(says: Option<Answer>) -> Arc<Person> {
        Arc::new(Person { says, asked: Mutex::default() })
    }

    fn asked(&self) -> Vec<(String, String, Option<String>)> {
        self.asked.lock().expect("asked").clone()
    }
}

#[async_trait::async_trait]
impl Approver for Person {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        self.asked.lock().expect("asked").push((q.title.into(), q.subject.into(), q.always.map(str::to_string)));
        self.says
    }
    fn has_a_person(&self) -> bool {
        self.says.is_some()
    }
}

/// A stand-in's program. A process of its own writes it: one this program had open could be held by a process another
/// test is starting, and running it then fails with "Text file busy".
fn program(path: &std::path::Path, text: &str) {
    let ok = std::process::Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
        .arg(path)
        .status()
        .expect("sh");
    assert!(ok.success());
}

struct Desk(tempfile::TempDir);

impl Desk {
    fn new() -> Desk {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("made.png"), PNG).expect("written");
        let at = d.path().display();
        let text = format!("#!/bin/sh\nPATH=/usr/bin:/bin\necho ran >> '{at}/ran'\ncp '{at}/made.png' \"$1\"\n");
        program(&d.path().join("grim"), &text);
        Desk(d)
    }

    fn tool(&self) -> Arc<dyn Tool> {
        let here = Here::with(&[("WAYLAND_DISPLAY", "x"), ("PATH", &self.0.path().to_string_lossy())]);
        Arc::new(Screenshot::offered(here).expect("a screen"))
    }

    /// How many pictures were taken.
    fn taken(&self) -> usize {
        std::fs::read_to_string(self.0.path().join("ran")).unwrap_or_default().lines().count()
    }
}

fn pictures(request: &Value) -> usize {
    request.to_string().matches("data:image/png;base64,").count()
}

/// The result of the call of a turn in which the model takes a picture.
async fn asked_for(desk: &Desk, person: Arc<Person>, mode: Mode, rules: Value) -> (String, usize, bool) {
    let d = tempfile::tempdir().expect("temp");
    let answers = vec![call(1, "screenshot", json!({})), say("Done.")];
    let (server, seen) = model(answers, "").await;
    let mut tools = file_tools();
    tools.push(desk.tool());
    let window = Window::new(Some(131_000), Some(32_768), Some(80), 25);
    let mut a = agent(&server, d.path(), tools, window, mode, "You are a coding agent.");
    a.policy.rules = Rules::from_setting(&rules);
    a.approver = person;
    a.turn("Take a screenshot and tell me what you see.", &mut Quiet).await.expect("a turn");
    let sent = main_requests(&seen);
    let result = a.history.iter().find(|m| m.tool_call_id.is_some()).expect("a result").content.clone();
    (result, pictures(&sent[1]), a.policy.has_outside_text())
}

#[tokio::test]
async fn the_person_is_asked_what_is_taken_and_the_model_is_shown_it() {
    for mode in [Mode::Ask, Mode::AutoEdit, Mode::Plan] {
        let (desk, person) = (Desk::new(), Person::new(Some(Answer::Yes)));
        let (result, shown, outside) = asked_for(&desk, person.clone(), mode, json!({})).await;
        let title = "Take a picture of your screen and show it to the model?".to_string();
        assert_eq!(person.asked(), [(title, "the whole screen".to_string(), None)], "{mode:?}, with no \"always\"");
        assert!(result.starts_with("A picture of the whole screen is in .code-arena/media/screen-"), "{result}");
        assert!(result.contains("the picture is shown to you"), "{result}");
        assert_eq!((shown, desk.taken()), (1, 1), "{mode:?}");
        assert!(outside, "a screen may show what strangers wrote");
    }
}

/// Its server refused a picture already.
#[tokio::test]
async fn none_is_taken_nor_asked_about_for_a_model_that_takes_no_pictures() {
    let d = tempfile::tempdir().expect("temp");
    let (server, _seen) = model(vec![call(1, "screenshot", json!({})), say("I cannot.")], "").await;
    let refusal = json!({"error": {"message": "m is not a multimodal model"}});
    wiremock::Mock::given(wiremock::matchers::body_string_contains("image_url"))
        .respond_with(wiremock::ResponseTemplate::new(400).set_body_json(refusal))
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    let (desk, person) = (Desk::new(), Person::new(Some(Answer::Yes)));
    let mut tools = file_tools();
    tools.push(desk.tool());
    let window = Window::new(Some(131_000), Some(32_768), Some(80), 25);
    let mut a = agent(&server, d.path(), tools, window, Mode::Ask, "You are a coding agent.");
    a.approver = person.clone();
    let mut shown = ca_llm::Message::user("this?");
    shown.images = vec![ca_llm::pictures::data_url("image/png", PNG)];
    let first = ca_llm::Request { model: a.model.clone(), messages: vec![shown], ..Default::default() };
    a.gateway.complete(&first, &mut ca_llm::Quiet).await.expect_err("refused");
    a.turn("Take a screenshot and tell me what you see.", &mut Quiet).await.expect("a turn");
    let result = a.history.iter().find(|m| m.tool_call_id.is_some()).expect("a result").content.clone();
    assert!(result.contains("none was taken of the screen"), "{result}");
    assert_eq!((desk.taken(), person.asked().len()), (0, 0));
}

/// Its server refused the message that carries a tool's pictures already: its chat template takes none after a result.
#[tokio::test]
async fn none_is_taken_for_a_model_whose_template_takes_no_pictures_from_tools_and_the_person_is_named_their_way() {
    let d = tempfile::tempdir().expect("temp");
    let (server, _seen) = model(vec![call(1, "screenshot", json!({})), say("I cannot.")], "").await;
    let refusal = json!({"error": {"message": "Conversation roles must alternate user/assistant/user/assistant/..."}});
    wiremock::Mock::given(wiremock::matchers::body_string_contains("the pictures of the calls above"))
        .respond_with(wiremock::ResponseTemplate::new(500).set_body_json(refusal))
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    let (desk, person) = (Desk::new(), Person::new(Some(Answer::Yes)));
    let mut tools = file_tools();
    tools.push(desk.tool());
    let window = Window::new(Some(131_000), Some(32_768), Some(80), 25);
    let mut a = agent(&server, d.path(), tools, window, Mode::Ask, "You are a coding agent.");
    a.approver = person.clone();
    let mut asked = ca_llm::Message::assistant("");
    asked.tool_calls = vec![ca_llm::ToolCall { id: "c0".into(), name: "read_file".into(), arguments: "{}".into() }];
    let mut shown = ca_llm::Message::tool("c0", "x.png");
    shown.images = vec![ca_llm::pictures::data_url("image/png", PNG)];
    let messages = vec![ca_llm::Message::user("this?"), asked, shown];
    let first = ca_llm::Request { model: a.model.clone(), messages, ..Default::default() };
    a.gateway.complete(&first, &mut ca_llm::Quiet).await.expect_err("refused");
    assert!(a.gateway.sees_pictures(&a.model).sent(), "a person's are sent on");
    a.turn("Take a screenshot and tell me what you see.", &mut Quiet).await.expect("a turn");
    let result = a.history.iter().find(|m| m.tool_call_id.is_some()).expect("a result").content.clone();
    assert!(result.contains("takes no pictures from tools") && result.contains("/screenshot"), "{result}");
    assert_eq!((desk.taken(), person.asked().len()), (0, 0));
}

#[tokio::test]
async fn a_no_takes_nothing() {
    let (desk, person) = (Desk::new(), Person::new(Some(Answer::No)));
    let (result, shown, _) = asked_for(&desk, person, Mode::Ask, json!({})).await;
    assert_eq!((shown, desk.taken()), (0, 0), "{result}");
}

#[tokio::test]
async fn where_nobody_is_there_only_a_rule_of_the_persons_takes_one() {
    for mode in [Mode::Ask, Mode::AutoEdit, Mode::Yolo] {
        let desk = Desk::new();
        let (result, shown, _) = asked_for(&desk, Person::new(None), mode, json!({})).await;
        assert_eq!((shown, desk.taken()), (0, 0), "{mode:?}: {result}");
        assert!(result.contains("This run cannot ask") && result.contains("permissions.allow"), "{result}");
        let ruled = asked_for(&desk, Person::new(None), mode, json!({"allow": ["screenshot"]})).await;
        assert_eq!((ruled.1, desk.taken()), (1, 1), "{mode:?}: {}", ruled.0);
    }
    // With the person there, yolo spares the question.
    let (desk, person) = (Desk::new(), Person::new(Some(Answer::No)));
    let (_, shown, _) = asked_for(&desk, person.clone(), Mode::Yolo, json!({})).await;
    assert_eq!((shown, person.asked().len()), (1, 0));
}

#[tokio::test]
async fn it_is_found_by_the_words_a_person_uses_where_it_is_only_listed() {
    let (desk, person) = (Desk::new(), Person::new(Some(Answer::Yes)));
    let d = tempfile::tempdir().expect("temp");
    let answers = vec![
        call(1, "load_tools", json!({"names": ["take a screenshot"]})),
        call(2, "take_screenshot", json!({})),
        say("Done."),
    ];
    let (server, seen) = model(answers, "").await;
    let window = Window::new(Some(131_000), Some(32_768), Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), window, Mode::Ask, "You are a coding agent.");
    a.deferred.push(desk.tool());
    a.approver = person;
    a.turn("What is on my screen?", &mut Quiet).await.expect("a turn");
    let results: Vec<&str> =
        a.history.iter().filter(|m| m.tool_call_id.is_some()).map(|m| m.content.as_str()).collect();
    assert_eq!(results[0], "Loaded screenshot: they can be called from now on.");
    assert!(results[1].starts_with("A picture of the whole screen"), "{}", results[1]);
    assert_eq!(pictures(main_requests(&seen).last().expect("sent")), 1);
}

/// A helper the model sends for one works under the session's rules: its question is the person's too.
#[tokio::test]
async fn a_sub_agent_asks_the_person_as_the_session_does_and_takes_none_where_nobody_is() {
    for (says, mode, taken) in [
        (Some(Answer::Yes), Mode::AutoEdit, 1),
        (Some(Answer::No), Mode::AutoEdit, 0),
        // Nobody is there: yolo is no word of theirs.
        (None, Mode::Yolo, 0),
    ] {
        let d = tempfile::tempdir().expect("temp");
        let (server, _seen) = model(vec![call(1, "screenshot", json!({})), say("Done.")], "").await;
        let (desk, person) = (Desk::new(), Person::new(says));
        let mut tools = file_tools();
        tools.push(desk.tool());
        let window = Window::new(Some(131_000), Some(32_768), Some(80), 25);
        let mut a = agent(&server, d.path(), tools, window, mode, "You are a coding agent.");
        a.approver = person.clone();
        let crew = common::crew_of(&a);
        let args = json!({"description": "look", "prompt": "Take a screenshot and say what you see."});
        let ctx = crew.ctx.clone();
        let o = ca_agent::task::TaskTool::new(Arc::new(Mutex::new(Some(crew)))).run(args, &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        let asked = person.asked();
        // The question is put each time; where nobody is, none answers it.
        assert_eq!((desk.taken(), asked.len()), (taken, 1), "{mode:?}: {asked:?}");
        assert!(asked.iter().all(|(title, _, always)| title.contains("your screen") && always.is_none()));
    }
}
