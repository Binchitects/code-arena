//! A question on the side (`/btw`, `/recap`): answered from the conversation as it stands, with no tool called and
//! nothing kept, and asked as the next request would begin, so the server's cache of the conversation serves it.

mod common;

use ca_agent::Window;
use ca_agent::policy::Mode;
use common::*;

#[tokio::test]
async fn a_side_question_is_answered_from_the_conversation_and_not_kept() {
    let dir = tempfile::tempdir().expect("temp");
    let (server, seen) =
        model(vec![say("First answer."), say("Side answer."), say("Second answer.")], "Summary.").await;
    let mut agent = agent(
        &server,
        dir.path(),
        file_tools(),
        Window::new(Some(1_000_000), Some(8_192), Some(90), 25),
        Mode::Yolo,
        "You are a coding agent.",
    );
    agent.turn("Hello.", &mut Quiet).await.expect("turn");
    let before = agent.history.clone();

    let said = agent.side_question("What did you say?").await.expect("answered");
    assert_eq!(said, "Side answer.");
    assert_eq!(agent.history, before, "nothing of the question or its answer is kept");

    agent.turn("Go on.", &mut Quiet).await.expect("turn");
    let all = all_requests(&seen);
    assert_eq!(all.len(), 3);
    let side = &all[1];
    assert_eq!(side["tool_choice"], "none", "no tool is called");
    assert_eq!(side["max_tokens"], 1_000);
    let side_msgs = side["messages"].as_array().expect("messages");
    assert_eq!(side_msgs.last().expect("last")["content"], "What did you say?");
    // The question is asked where the next message goes: what comes before it is what the next request begins with.
    let next = all[2]["messages"].as_array().expect("messages");
    assert_eq!(&next[..side_msgs.len() - 1], &side_msgs[..side_msgs.len() - 1]);
    assert_eq!(all[2]["tools"], side["tools"], "the same tools, so the same prompt's head");
    assert!(next.iter().all(|m| m["content"] != "What did you say?" && m["content"] != "Side answer."));
}

/// The person's words on the side are theirs as a message's are: a `UserPromptSubmit` hook that blocks them keeps them
/// from the model, and one that blocks a message before its turn is run once, by the check before the turn.
#[cfg(unix)]
#[tokio::test]
async fn a_prompt_hook_guards_a_side_question_and_runs_once_for_a_message() {
    let dir = tempfile::tempdir().expect("temp");
    let (server, seen) = model(vec![say("First answer."), say("Side answer.")], "Summary.").await;
    let mut agent = agent(
        &server,
        dir.path(),
        file_tools(),
        Window::new(Some(1_000_000), Some(8_192), Some(90), 25),
        Mode::Yolo,
        "You are a coding agent.",
    );
    let runs = dir.path().join("runs");
    let line =
        format!("echo x >> '{}'; grep -q secret && {{ echo 'no secrets' >&2; exit 2; }} || exit 0", runs.display());
    let (list, problems) =
        ca_agent::hooks::parse(&serde_json::json!({"UserPromptSubmit": [{"hooks": [{"command": line}]}]}), "test");
    assert!(problems.is_empty(), "{problems:?}");
    agent.hooks =
        std::sync::Arc::new(ca_agent::hooks::Hooks { list, cwd: dir.path().to_path_buf(), ..Default::default() });

    let e = agent.side_question("what does secret do").await.expect_err("blocked");
    assert!(e.to_string().contains("no secrets"), "{e}");
    assert!(all_requests(&seen).is_empty(), "the model was not asked");

    // Checked before its turn: blocked, and the turn says so without running the hook again.
    assert!(agent.check_prompt("a secret").await);
    let e = agent.turn("a secret", &mut Quiet).await.expect_err("blocked");
    assert!(e.to_string().contains("no secrets"), "{e}");
    assert_eq!(std::fs::read_to_string(&runs).expect("ran").lines().count(), 2, "once for each");
    assert!(all_requests(&seen).is_empty());
    // Checked and let through: the turn goes on with what the check said.
    assert!(!agent.check_prompt("Hello.").await);
    agent.turn("Hello.", &mut Quiet).await.expect("turn");
    assert_eq!(std::fs::read_to_string(&runs).expect("ran").lines().count(), 3);
    assert_eq!(all_requests(&seen).len(), 1);
}
