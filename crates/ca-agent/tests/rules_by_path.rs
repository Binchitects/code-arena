//! A rule by path is said once, after the result of the call that read or changed a file it is for, and again once a
//! compaction has taken it out; the start of the requests stays as it was.

mod common;

use std::sync::Arc;

use ca_agent::Window;
use ca_agent::policy::Mode;
use common::{Quiet, call, say};
use serde_json::{Value, json};

const RULE: &str = "Check the token before the body.";

/// The tool results of a request that hold the rule.
fn said(request: &Value) -> usize {
    let messages = request["messages"].as_array().expect("messages");
    messages.iter().filter(|m| m["role"] == "tool" && m["content"].as_str().is_some_and(|c| c.contains(RULE))).count()
}

#[tokio::test]
async fn a_rule_is_said_with_the_first_file_it_is_for_and_again_after_a_compaction() {
    let answers = vec![
        call(1, "read_file", json!({"path": "notes.md"})),
        call(2, "read_file", json!({"path": "src/api/a.rs"})),
        call(3, "write_file", json!({"path": "src/api/b.rs", "content": "two\n"})),
        say("Read."),
        say("Nothing more."),
        call(4, "write_file", json!({"path": "src/api/c.rs", "content": "three\n"})),
        say("Written."),
    ];
    let (server, seen) = common::model(answers, "## Goal\nread the api").await;
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("src/api")).expect("mkdir");
    std::fs::create_dir_all(root.join(".code-arena/rules")).expect("mkdir");
    std::fs::write(root.join("src/api/a.rs"), "one\n").expect("write");
    std::fs::write(root.join("notes.md"), "note\n").expect("write");
    std::fs::write(root.join(".code-arena/rules/api.md"), format!("---\npaths: src/api/**\n---\n{RULE}\n"))
        .expect("write");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, &root, common::file_tools(), window, Mode::Yolo, "system");
    a.ctx.rules = Arc::new(ca_agent::rules::load(&root, &dir.path().join("config"), 32_768).by_path);

    a.turn("read the api", &mut Quiet).await.expect("turn");
    let asked = common::main_requests(&seen);
    assert_eq!(asked.iter().map(said).collect::<Vec<_>>(), [0, 0, 1, 1], "once, and not for notes.md");
    assert_eq!(asked[0]["messages"][0], asked[3]["messages"][0], "the start of the requests stays");
    let lines = ca_agent::rules::lines(&a.ctx.rules, &a.history);
    assert_eq!(lines, [".code-arena/rules/api.md: for src/api/**, read now"]);

    a.turn("more?", &mut Quiet).await.expect("turn");
    a.compact_with(&mut Quiet, true, None).await.expect("compact").expect("a summary");
    assert!(ca_agent::rules::lines(&a.ctx.rules, &a.history)[0].ends_with("not read yet"));
    a.turn("write another", &mut Quiet).await.expect("turn");
    assert_eq!(said(common::main_requests(&seen).last().expect("a request")), 1, "said again");
}

#[tokio::test]
async fn a_file_sent_by_a_mention_brings_its_rule_with_the_message_and_it_is_not_said_again() {
    let answers = vec![call(1, "read_file", json!({"path": "src/api/a.rs"})), say("Read."), say("Again.")];
    let (server, seen) = common::model(answers, "").await;
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("src/api")).expect("mkdir");
    std::fs::create_dir_all(root.join(".code-arena/rules")).expect("mkdir");
    std::fs::write(root.join("src/api/a.rs"), "one\n").expect("write");
    std::fs::write(root.join(".code-arena/rules/api.md"), format!("---\npaths: src/api/**\n---\n{RULE}\n"))
        .expect("write");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, &root, common::file_tools(), window, Mode::Yolo, "system");
    a.ctx.rules = Arc::new(ca_agent::rules::load(&root, &dir.path().join("config"), 32_768).by_path);
    a.turn("change @src/api/a.rs", &mut Quiet).await.expect("turn");
    a.turn("and @src/api/a.rs once more", &mut Quiet).await.expect("turn");
    let asked = common::main_requests(&seen);
    assert!(asked[0]["messages"][1]["content"].as_str().is_some_and(|c| c.contains(RULE)), "{}", asked[0]);
    assert_eq!(asked[2].to_string().matches(RULE).count(), 1, "{}", asked[2]);
    assert!(ca_agent::rules::lines(&a.ctx.rules, &a.history)[0].ends_with("read now"));
}
