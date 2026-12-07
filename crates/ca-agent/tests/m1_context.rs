//! A small window's context: large results within their budget.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ca_agent::Window;
use ca_agent::policy::Mode;
use common::*;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

/// One answer per request, whatever it asks; a request past the last one is refused.
struct InOrder {
    answers: Vec<String>,
    at: AtomicUsize,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for InOrder {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        self.seen.lock().expect("lock").push(serde_json::from_slice(&req.body).expect("json"));
        match self.answers.get(self.at.fetch_add(1, Ordering::SeqCst)) {
            Some(a) => ResponseTemplate::new(200).set_body_string(a.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_large_results_view_is_within_the_result_budget() {
    let command = "i=0; while [ $i -lt 400 ]; do i=$((i+1)); printf 'line %d %0250d\\n' $i 0; [ $i -eq 200 ] && echo 'error: in the middle'; done";
    for (size, errors) in [(16_384u64, true), (32_768, true)] {
        let server = MockServer::start().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let step = call(1, "run_shell", json!({"command": command}));
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(InOrder { answers: vec![step, say("ok")], at: AtomicUsize::new(0), seen: seen.clone() })
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let window = Window::new(Some(size), Some(4_096), Some(80), 25);
        let mut a = agent(&server, dir.path(), shell_tools(), window, Mode::Yolo, "sys");
        a.turn("run it", &mut Quiet).await.expect("turn");
        let seen = seen.lock().expect("lock");
        let view = seen[1]["messages"].as_array().expect("m").last().expect("last")["content"].as_str().expect("t");
        let most = a.ctx.result_chars;
        assert!(view.chars().count() <= most, "{} characters of a budget of {most}", view.chars().count());
        assert!(view.chars().count() > most * 3 / 5, "the budget is used: {}", view.chars().count());
        assert!(view.contains("It is kept as r1: read_result"), "{view}");
        assert!(view.contains("line 1 0") && view.contains("line 400 0"), "its start and its end");
        assert!(!errors || view.contains("error: in the middle"), "{view}");
    }
}
