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
