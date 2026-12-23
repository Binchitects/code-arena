//! A turn Code Arena ended during (it was closed, killed, or the machine went down): whether the session's last turn
//! is one, and what the model is told when it is gone on with. A run that is kept going (`keep_going`) goes on by
//! itself; in a conversation the person is offered it (`/continue`, the window's and the page's Continue), and
//! nothing goes on unasked.

use std::sync::Arc;

use ca_llm::{Message, Role};
use ca_session::Store;
use ca_tools::Tool;

use super::Prepared;

/// The most calls the model is reminded of by name, and how much of each: a small window has room for them.
const NAMED: usize = 6;
const NAMED_CHARS: usize = 160;

/// The offer, as the terminal says it.
pub const OFFER: &str = "The last turn was cut off: Code Arena closed before it ended. /continue goes on with it; nothing runs until you say so.";

/// Said when there is no such turn.
pub const NONE: &str = "Nothing to go on with: the last turn was not cut off.";

/// How the request at `seq` is kept to have ended ("ok", "running", "interrupted" ...; none: not said).
pub fn ended_of(store: &Store, session: &str, seq: i64) -> Option<String> {
    let details = store.details(session, seq).ok()?.remove(&seq)?;
    details["ended"].as_str().map(str::to_string)
}

/// Whether the session's last turn is one Code Arena ended during. It reads that turn: asked when a session is taken
/// up, not while a turn runs.
pub fn last_turn_was(store: &Store, session: &str) -> bool {
    let Ok(page) = store.page(session, 1, None) else { return false };
    let request = page.messages.first().filter(|m| m.message.role == Role::User).map(|m| m.seq);
    request.and_then(|seq| ended_of(store, session, seq)).as_deref() == Some("interrupted")
}

/// Whether another Code Arena that runs now holds the session: its turn is at work there, and is not this process's to
/// call ended.
pub fn held_elsewhere(store: &Store, session: &str) -> bool {
    let Ok(Some(held)) = store.held(session) else { return false };
    if held == super::holder() {
        return false;
    }
    let Ok(by) = serde_json::from_str::<crate::schedules::Proc>(&held) else { return false };
    match by.alive() {
        Some(false) => false,
        Some(true) if by.start.is_some() => true,
        // Where nothing tells the process from a later one given its id, or processes are not looked at: its record
        // among the running ones, whose lock no other holds.
        _ => store.file().is_some_and(|f| {
            let open = ca_session::live::read(&ca_session::live::folder(&f));
            open.iter().any(|l| l.session == session && l.pid == by.pid)
        }),
    }
}

/// The calls of the model's last answer that gave no result, each as its tool and what it was about, in their order.
fn unanswered<'a>(history: &[Message], tools: impl Iterator<Item = &'a Arc<dyn Tool>> + Clone) -> Vec<String> {
    let Some(at) = history.iter().rposition(|m| m.role == Role::Assistant) else { return vec![] };
    let answered = |id: &str| {
        history[at + 1..].iter().any(|m| {
            m.role == Role::Tool && m.tool_call_id.as_deref() == Some(id) && !m.content.starts_with(ca_agent::NOT_ENDED)
        })
    };
    history[at]
        .tool_calls
        .iter()
        .filter(|c| !answered(&c.id))
        .map(|c| {
            let tool = tools.clone().find(|t| t.def().name == c.name);
            let args = serde_json::from_str::<serde_json::Value>(&c.arguments).ok();
            let subject = tool.zip(args).map(|(t, a)| t.subject(&a)).unwrap_or_default();
            let line = subject.lines().next().unwrap_or("");
            let mut shown: String = line.chars().take(NAMED_CHARS).collect();
            if shown.len() < subject.len() {
                shown.push('\u{2026}');
            }
            format!("{} {shown}", c.name).trim_end().to_string()
        })
        .collect()
}

/// What the model is told as the turn is gone on with: that it was cut off, and which calls gave no result, which it
/// is to look at before it makes one of them again; and where the worktree of a sub-agent is that ended with it, whose
/// changes are not in the folder. The person is told of that too.
pub async fn words(p: &Prepared) -> String {
    let agent = &p.agent;
    let left = ca_agent::worktree::left_behind(&agent.ctx).await;
    if let Ok(mut n) = p.notices.lock() {
        n.extend(left.iter().map(|l| (true, l.clone())));
    }
    said(&unanswered(&agent.history, agent.tools.iter().chain(&agent.deferred)), &left)
}

/// How the note begins that a turn is gone on with.
const BEGINS: &str = "(Code Arena: the turn before this was cut off";

/// How many turns that were each cut off and gone on with are looked through for the request they are of.
const CHAIN: i64 = 20;

/// The request that a turn which begins with `message` goes on with: the one of the turn that was cut off, or, where
/// that went on with another, that one's. None: it goes on with none. It reads the store only for such a message.
pub fn request_of(store: &Store, session: &str, message: &str) -> Option<String> {
    if !message.contains(BEGINS) {
        return None;
    }
    let all = store.page(session, CHAIN, None).ok()?.messages;
    let details = store.details(session, all.first()?.seq).ok()?;
    // A turn's request is the one that keeps how the turn ended.
    all.into_iter()
        .rev()
        .filter(|m| m.message.role == Role::User && details.get(&m.seq).is_some_and(|d| !d["ended"].is_null()))
        .map(|m| m.message.content)
        .find(|c| !c.contains(BEGINS))
}

fn said(calls: &[String], left: &[String]) -> String {
    let mut s = format!("{BEGINS}: the program ended while it ran. ");
    if calls.is_empty() {
        s.push_str("Every call it made has its result above.");
    } else {
        s.push_str("These calls gave no result. Each may have taken effect, in part too, or may run on still:");
        for c in calls.iter().take(NAMED) {
            s.push_str("\n- ");
            s.push_str(c);
        }
        if calls.len() > NAMED {
            s.push_str(&format!("\n- and {} more", calls.len() - NAMED));
        }
        s.push_str(
            "\nLook what each of them did (the files, git status, whatever it changes) before you make it again.",
        );
    }
    if !left.is_empty() {
        for l in left.iter().take(NAMED) {
            s.push('\n');
            s.push_str(l);
        }
        s.push_str(" Its changes are not in the folder: compare, and take over what the task needs.");
    }
    s.push_str(
        " Commands that ran in the background are not followed any more. Go on with the task from where it stands.)",
    );
    s
}

/// `/continue` and the faces' Continue: the turn cut off is gone on with as the session's next. Refused when the last
/// turn was not cut off.
pub async fn go_on(p: &mut Prepared) -> Result<(), &'static str> {
    if !p.store.lock().is_ok_and(|s| last_turn_was(&s, &p.session)) {
        return Err(NONE);
    }
    let note = words(p).await;
    // A goal worked on goes on by its own words, which its turns are told from.
    p.said_next = Some(match p.goals.get().prompt() {
        Some(goal) => format!("{goal}\n\n{note}"),
        None => note,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asks(calls: &[(&str, &str, serde_json::Value)]) -> Message {
        let mut m = Message::assistant("");
        m.tool_calls = calls
            .iter()
            .map(|(id, name, args)| ca_llm::ToolCall {
                id: id.to_string(),
                name: name.to_string(),
                arguments: args.to_string(),
            })
            .collect();
        m
    }

    #[test]
    fn the_calls_that_gave_no_result_are_named_and_those_that_did_are_not() {
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ca_tools::RunShell)];
        let calls = asks(&[
            ("a", "run_shell", json!({"command": "cargo test"})),
            ("b", "run_shell", json!({"command": "cargo publish\necho done"})),
            ("c", "gone_tool", json!({})),
        ]);
        let mut history = vec![Message::user("go"), calls, Message::tool("a", "ok")];
        assert_eq!(unanswered(&history, tools.iter()), ["run_shell cargo publish\u{2026}", "gone_tool"]);
        // One closed when the session was taken up before is without a result still, until the model answers.
        history.push(Message::tool("b", ca_agent::NOT_ENDED));
        history.push(Message::user("(Code Arena: go on)"));
        assert_eq!(unanswered(&history, tools.iter()).len(), 2);
        history.push(Message::assistant("I look."));
        assert_eq!(unanswered(&history, tools.iter()), Vec::<String>::new());
    }

    #[test]
    fn the_note_says_that_a_call_may_have_taken_effect_and_stays_short() {
        let many: Vec<String> = (0..40).map(|n| format!("run_shell {n} {}", "x".repeat(150))).collect();
        let s = said(&many, &[]);
        assert!(s.contains("may have taken effect") && s.contains("and 34 more") && s.contains("before you"), "{s}");
        assert!(s.len() < 1800, "{}", s.len());
        assert!(super::super::is_note(&s), "it is no question of the person's");
        assert!(said(&[], &[]).contains("has its result above"));
        let s = said(&[], &["A worktree was left: /c/wt-1/p.".into()]);
        assert!(s.contains("left: /c/wt-1/p. Its changes are not in the folder"), "{s}");
    }

    #[test]
    fn a_session_is_offered_only_while_its_last_turn_is_the_one_cut_off() {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("session");
        assert!(!last_turn_was(&store, &id), "an empty one");
        let seq = store.append(&id, &Message::user("go"), true).expect("kept");
        super::super::mark_turn(&store, &id, seq, &json!(super::super::OPEN));
        store.append(&id, &Message::assistant("I look."), false).expect("kept");
        assert!(!last_turn_was(&store, &id), "it runs");
        super::super::end_turn(&store, &id, super::super::Ended::Interrupted);
        assert!(last_turn_was(&store, &id));
        let next = store.append(&id, &Message::user("go on"), true).expect("kept");
        super::super::mark_turn(&store, &id, next, &json!(super::super::OPEN));
        super::super::end_turn(&store, &id, super::super::Ended::Stopped);
        assert!(!last_turn_was(&store, &id), "the person stopped the one after it");
    }

    #[test]
    fn a_turn_gone_on_with_is_told_by_the_request_it_began_with_through_every_cut() {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("session");
        let turn = |text: &str| {
            let seq = store.append(&id, &Message::user(text), true).expect("kept");
            super::super::mark_turn(&store, &id, seq, &json!("interrupted"));
            store.append(&id, &Message::user("(sent while it worked)"), false).expect("kept");
        };
        let note = said(&[], &[]);
        turn("the first");
        turn("mend it");
        turn(&note);
        assert_eq!(request_of(&store, &id, &note).as_deref(), Some("mend it"));
        assert_eq!(request_of(&store, &id, &format!("A goal.\n\n{note}")).as_deref(), Some("mend it"));
        assert_eq!(request_of(&store, &id, "go on"), None, "the person's own words are a turn of their own");
    }

    #[test]
    fn a_session_this_process_holds_is_not_held_elsewhere_and_one_whose_holder_ended_is_not_held() {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("session");
        assert!(!held_elsewhere(&store, &id));
        store.hold(&id, Some(&super::super::holder())).expect("held");
        assert!(!held_elsewhere(&store, &id));
        // A process id no system gives.
        store.hold(&id, Some(r#"{"pid": 4294967294, "start": 1}"#)).expect("held");
        assert!(!held_elsewhere(&store, &id));
        // One that runs, given the id of the process that held it: this system did not say when that one started.
        store.hold(&id, Some(&json!({"pid": std::process::id(), "start": null}).to_string())).expect("held");
        assert!(!held_elsewhere(&store, &id), "no record says that it has the session");
    }
}
