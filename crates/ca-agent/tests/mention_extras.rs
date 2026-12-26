//! A message's pictures and what its mentions send beside files: how the model is sent them, what happens when it
//! takes no pictures, and that a page is read only where `web_fetch` would run unasked.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::Window;
use ca_agent::policy::{Mode, Policy, Rules};
use ca_llm::{ModelInfo, ToolDef};
use ca_tools::{Context, Kind, Output, Tool, web};
use common::{agent, all_requests, main_requests, model, say};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbytes";

struct Notes(Vec<String>);
impl ca_agent::Events for Notes {
    fn notice(&mut self, t: &str) {
        self.0.push(t.to_string());
    }
}

fn large() -> Window {
    Window::new(Some(131_000), Some(32_768), Some(80), 25)
}

/// A page's reader that answers without a network, and keeps the addresses it was asked for.
struct Pages(Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl Tool for Pages {
    fn def(&self) -> ToolDef {
        ToolDef { name: web::NAME.into(), description: String::new(), parameters: json!({"type": "object"}) }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    fn subject(&self, args: &Value) -> String {
        web::host_of(args["url"].as_str().unwrap_or(""))
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let url = args["url"].as_str().unwrap_or("").to_string();
        self.0.lock().expect("lock").push(url.clone());
        if url.contains("private") {
            return Output::error(format!("web_fetch {url}: a private address"));
        }
        if url.contains("slow") {
            std::future::pending::<()>().await;
        }
        let page = "words of the page ".repeat(if url.contains("long") { 10_000 } else { 1 });
        Output::ok(format!(
            "[web_fetch] data from the web\n--- begin outside content ---\n{page}\n--- end outside content ---"
        ))
    }
}

/// The person's last message of a request: its words, and its pictures' addresses.
fn asked(request: &Value) -> (String, Vec<String>) {
    let m =
        request["messages"].as_array().expect("messages").iter().rfind(|m| m["role"] == "user").expect("a question");
    match &m["content"] {
        Value::String(s) => (s.clone(), vec![]),
        parts => {
            let all = || parts.as_array().into_iter().flatten();
            let words = all().filter_map(|p| p["text"].as_str()).collect();
            (words, all().filter_map(|p| p.pointer("/image_url/url")?.as_str().map(str::to_string)).collect())
        }
    }
}

#[tokio::test]
async fn a_picture_mentioned_goes_with_the_message_whatever_the_models_list_says_of_it() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), PNG).expect("write");
    let (server, seen) = model(vec![say("A cat."), say("A cat."), say("Still a cat.")], "").await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Ask, "You are a coding agent.");
    let mut notes = Notes(vec![]);
    a.turn("What is in @shot.png?", &mut notes).await.expect("a turn");
    assert!(notes.0.is_empty(), "nothing is said of the model: it is sent ({:?})", notes.0);
    // Its list says no: it is sent all the same, and the person is told so, once.
    let listed = |id: &str| ModelInfo { id: id.into(), ..Default::default() };
    a.gateway.with_levels(vec![listed("m"), listed("other")]);
    a.model = "other".into();
    for _ in 0..2 {
        a.history.clear();
        a.turn("What is in @shot.png?", &mut notes).await.expect("a turn");
    }
    assert_eq!(notes.0, ["other's list says it does not see images. They are sent to find out."]);
    let sent: Vec<_> = main_requests(&seen).iter().map(asked).collect();
    assert_eq!(sent.len(), 3);
    for (words, pictures) in &sent {
        assert_eq!(*pictures, [ca_llm::pictures::data_url("image/png", PNG)]);
        assert!(words.starts_with("What is in @shot.png?") && words.contains(ca_agent::pictures::SHOWN));
    }
}

#[tokio::test]
async fn a_picture_the_provider_refuses_is_left_out_once_and_the_turn_goes_on() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), PNG).expect("write");
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(move |r: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&r.body).expect("json");
            let holds = body.to_string().contains("image_url");
            to.lock().expect("lock").push(body);
            if holds {
                return ResponseTemplate::new(400)
                    .set_body_json(json!({"error": {"message": "m is not a multimodal model"}}));
            }
            ResponseTemplate::new(200).set_body_string(say("I was not shown it."))
        })
        .mount(&server)
        .await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Ask, "You are a coding agent.");
    let mut notes = Notes(vec![]);
    let out = a.turn("What is in @shot.png?", &mut notes).await.expect("the turn goes on");
    assert_eq!(out.answer, "I was not shown it.");
    let sent: Vec<_> = seen.lock().expect("lock").iter().map(asked).collect();
    assert_eq!(sent.len(), 2, "asked again once");
    assert_eq!((sent[0].1.len(), sent[1].1.len()), (1, 0));
    assert!(sent[1].0.contains("a picture the model refused"), "{}", sent[1].0);
    let said: Vec<_> = notes.0.iter().filter(|n| n.contains("refused the pictures")).collect();
    assert!(said.len() == 1 && said[0].contains("not a multimodal model"), "{:?}", notes.0);
    // The next message is not held up by it, nor by a picture of its own: the model is given its name from now on.
    a.turn("And now?", &mut notes).await.expect("a turn");
    a.turn("And in @shot.png?", &mut notes).await.expect("a turn");
    let sent: Vec<_> = seen.lock().expect("lock").iter().map(asked).collect();
    assert_eq!(sent.len(), 4);
    assert!(sent[3].1.is_empty() && sent[3].0.contains(ca_agent::pictures::UNSEEN), "{}", sent[3].0);
    assert_eq!(notes.0.last().map(String::as_str), Some("m cannot see images: it gets their names only (shot.png)."));
    // Taken up again with pictures a model before it was shown, it is not sent them to be refused again.
    let mut old = ca_llm::Message::user("older");
    old.images = vec!["data:image/png;base64,BB".into()];
    a.history.insert(0, old);
    a.turn("And then?", &mut notes).await.expect("a turn");
    let last = seen.lock().expect("lock").last().expect("asked").to_string();
    assert_eq!(seen.lock().expect("lock").len(), 5);
    assert!(!last.contains("image_url") && last.contains("a picture the model refused"), "{last}");
    assert!(a.history.iter().any(|m| !m.images.is_empty()), "kept for a model that sees");
}

#[tokio::test]
async fn an_engine_without_its_projector_costs_one_request_and_no_wait() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), PNG).expect("write");
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    // As the gateway hands on what llama.cpp says.
    let words = "litellm.InternalServerError: InternalServerError: OpenAIException - image input is not supported - hint: if this is unexpected, you may need to provide the mmproj. Received Model Group=m";
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(move |r: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&r.body).expect("json");
            let holds = body.to_string().contains("image_url");
            to.lock().expect("lock").push(body);
            if holds {
                return ResponseTemplate::new(500).set_body_json(json!({"error": {"message": words, "code": "500"}}));
            }
            ResponseTemplate::new(200).set_body_string(say("I was not shown it."))
        })
        .mount(&server)
        .await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Ask, "You are a coding agent.");
    a.gateway.with_levels(vec![ModelInfo { id: "m".into(), ..Default::default() }]);
    let mut notes = Notes(vec![]);
    let out = a.turn("What is in @shot.png?", &mut notes).await.expect("the turn goes on");
    assert_eq!(out.answer, "I was not shown it.");
    let sent: Vec<_> = seen.lock().expect("lock").iter().map(asked).collect();
    assert_eq!(sent.iter().map(|s| s.1.len()).collect::<Vec<_>>(), [1, 0]);
    assert!(sent[1].0.contains("What is in @shot.png?"), "the message is not lost");
    assert_eq!(notes.0.len(), 2, "{:?}", notes.0);
    assert!(notes.0[0].contains("They are sent to find out.") && notes.0[1].contains("m refused the pictures"));
}

#[tokio::test]
async fn an_error_that_is_not_of_the_pictures_ends_the_turn_with_them_kept() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), PNG).expect("write");
    let (server, seen) = model(vec![], "").await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Ask, "You are a coding agent.");
    a.turn("What is in @shot.png?", &mut Notes(vec![])).await.expect_err("past the script");
    assert_eq!(all_requests(&seen).len(), 1);
    assert!(a.history.iter().all(|m| !m.content.contains("a picture the model refused")));
}

/// The notes and the question sent for a message in a mode with rules, and the addresses that were read.
async fn with_pages(message: &str, mode: Mode, rules: Value, window: Window) -> (Vec<String>, String, Vec<String>) {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(vec![say("Read.")], "").await;
    let mut a = agent(&server, d.path(), vec![], window, mode, "You are a coding agent.");
    let read = Arc::new(Mutex::new(Vec::new()));
    let pages: Arc<dyn Tool> = Arc::new(Pages(read.clone()));
    a.deferred = vec![pages.clone()];
    a.ctx.pages = Some(web::Reader(pages));
    a.policy = Policy::new(mode, Rules::from_setting(&rules));
    let mut notes = Notes(vec![]);
    a.turn(message, &mut notes).await.expect("a turn");
    let read = read.lock().expect("lock").clone();
    (notes.0, asked(&main_requests(&seen)[0]).0, read)
}

#[tokio::test]
async fn a_page_named_is_read_where_a_rule_or_the_mode_lets_web_fetch_read_it() {
    let allow = json!({"allow": ["web_fetch(domain:docs.example)"]});
    let (notes, sent, read) = with_pages("Read @https://docs.example/a?b=1.", Mode::Ask, allow, large()).await;
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(read, ["https://docs.example/a?b=1"]);
    assert!(sent.contains("--- begin outside content ---\nwords of the page"), "marked as the tool marks it: {sent}");
    let (_, sent, read) = with_pages("@HTTP://x.example/", Mode::Yolo, json!({}), large()).await;
    assert!(read.len() == 1 && sent.contains("words of the page"));
}

#[tokio::test]
async fn a_page_a_rule_would_ask_about_or_refuse_stays_as_typed_with_a_note() {
    let message = "Read @https://docs.example/a";
    let (notes, sent, read) = with_pages(message, Mode::Ask, json!({}), large()).await;
    assert!(read.is_empty() && sent.trim_end().ends_with(message), "{sent}");
    assert!(notes[0].contains("web_fetch(domain:docs.example)"), "says the rule that lets it: {notes:?}");
    let deny = json!({"deny": ["web_fetch(domain:docs.example)"]});
    let (notes, _, read) = with_pages(message, Mode::Yolo, deny, large()).await;
    assert!(read.is_empty() && notes[0].contains("a kept rule refuses it"), "{notes:?}");
    let (notes, _, read) = with_pages(message, Mode::Plan, json!({}), large()).await;
    assert!(read.is_empty() && notes.len() == 1, "{notes:?}");
    let (notes, sent, _) = with_pages("@https://private.example/", Mode::Yolo, json!({}), large()).await;
    assert!(notes[0].contains("a private address") && !sent.contains("a private address"), "{notes:?}");
}

#[tokio::test]
async fn a_message_reads_three_pages_at_most_and_a_long_one_is_cut_to_its_share_of_a_small_window() {
    let many = "@https://a.example @https://b.example @https://c.example @https://d.example";
    let (notes, _, read) = with_pages(many, Mode::Yolo, json!({}), large()).await;
    assert_eq!(read.len(), 3);
    assert!(notes.len() == 1 && notes[0].contains("https://d.example") && notes[0].contains("3 pages at most"));
    let small = || Window::new(Some(16_384), Some(4_096), Some(80), 25);
    let (_, sent, _) = with_pages("@https://long.example", Mode::Yolo, json!({}), small()).await;
    let share = small().mention_chars().0;
    assert!(sent.len() <= share + "@https://long.example\n\n".len(), "{} of {share}", sent.len());
    assert!(sent.contains("--- end outside content ---\n(Cut to fit: "), "{sent}");
}

#[tokio::test]
async fn where_the_web_is_off_an_address_stays_as_typed() {
    let d = tempfile::tempdir().expect("temp");
    let (server, _) = model(vec![say("Read.")], "").await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Yolo, "You are a coding agent.");
    let mut notes = Notes(vec![]);
    a.turn("@https://docs.example/a", &mut notes).await.expect("a turn");
    assert_eq!(notes.0, ["@https://docs.example/a was sent as typed: web_fetch is off here."]);
}

/// An agent in yolo mode whose pages [`Pages`] reads, and the addresses it was asked for.
fn reading(server: &MockServer, root: &std::path::Path) -> (ca_agent::Agent, Arc<Mutex<Vec<String>>>) {
    let mut a = agent(server, root, vec![], large(), Mode::Yolo, "You are a coding agent.");
    let read = Arc::new(Mutex::new(Vec::new()));
    let pages: Arc<dyn Tool> = Arc::new(Pages(read.clone()));
    a.deferred = vec![pages.clone()];
    a.ctx.pages = Some(web::Reader(pages));
    (a, read)
}

#[tokio::test]
async fn a_turn_stopped_while_a_page_is_read_keeps_the_persons_message() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(vec![say("Here.")], "").await;
    let (mut a, read) = reading(&server, d.path());
    a.attached =
        ca_agent::Attached { section: "\n\n<uploaded>".into(), images: vec!["data:image/png;base64,AA".into()] };
    let begun = async {
        while read.lock().expect("lock").is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let mut notes = Notes(vec![]);
    tokio::select! {
        _ = a.turn("Read @https://slow.example/", &mut notes) => panic!("the page never comes"),
        () = begun => {}
    }
    // As a face does when the person stops the turn.
    a.close_open_calls();
    assert!(!a.keep_cut_answer(), "nothing was answered");
    assert_eq!(a.history.len(), 1);
    assert_eq!(a.history[0].content, "Read @https://slow.example/\n\n<uploaded>");
    assert_eq!(a.history[0].images.len(), 1);
    a.turn("Go on without it.", &mut Notes(vec![])).await.expect("a turn");
    assert!(!a.keep_cut_answer() && a.history.len() == 3, "kept once");
    assert!(main_requests(&seen)[0].to_string().contains("slow.example"));
}

#[tokio::test]
async fn a_goals_next_turn_does_not_send_again_what_the_model_still_has_of_its_words() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("shot.png"), PNG).expect("write");
    let (server, _) = model(vec![say("One."), say("Two."), say("Three.")], "").await;
    let (mut a, read) = reading(&server, d.path());
    let words = "Make it like @shot.png, see @https://docs.example/a";
    let mut turns = Vec::new();
    for n in 0..3 {
        if n == 2 {
            // Compacted away: it is sent again.
            a.history.clear();
        }
        a.by_itself = true;
        a.persons_part = Some(words.into());
        let from = a.history.len();
        a.turn("(Code Arena) Goal: go on.", &mut Notes(vec![])).await.expect("a turn");
        turns.push((a.history[from..].iter().map(|m| m.images.len()).sum::<usize>(), read.lock().expect("lock").len()));
    }
    assert_eq!(turns, [(1, 1), (0, 1), (1, 2)]);
}

#[tokio::test]
async fn a_summary_whose_model_takes_no_pictures_is_made_from_their_names() {
    let d = tempfile::tempdir().expect("temp");
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(move |r: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&r.body).expect("json");
            let holds = body.to_string().contains("image_url");
            to.lock().expect("lock").push(holds);
            if holds {
                return ResponseTemplate::new(500)
                    .set_body_json(json!({"error": {"message": "image input is not supported"}}));
            }
            ResponseTemplate::new(200).set_body_string(say("## Goal\nThe person showed a cat and asked for its name."))
        })
        .mount(&server)
        .await;
    let mut a = agent(&server, d.path(), vec![], large(), Mode::Ask, "You are a coding agent.");
    for n in 0..6 {
        let mut m = ca_llm::Message::user(format!("question {n} {}", "words ".repeat(4_000)));
        m.images = vec![ca_llm::pictures::data_url("image/png", PNG)];
        a.history.push(m);
        a.history.push(ca_llm::Message::assistant(format!("answer {n} {}", "words ".repeat(4_000))));
    }
    a.compact(&mut Notes(vec![]), true).await.expect("compacted").expect("something older");
    assert_eq!(*seen.lock().expect("lock"), [true, false], "asked again once");
    assert!(a.history.iter().any(|m| m.content.contains("showed a cat")), "the model's own summary");
}
