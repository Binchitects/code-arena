//! The model proposes commits: given the changes by hunk (with ids) and the repository's last subjects (its style), it
//! answers with one `propose_commits` call: groups, each a message (a subject under 72 characters and a body saying
//! why) and its hunks. Every hunk must be in exactly one group; a proposal that is not is asked once more with why,
//! and failing again, one commit is made of all of it.

use ca_llm::{Finish, Gateway, Message, Request, Thinking, ToolDef};
use ca_tools::commits::Hunk;
use serde_json::{Value, json};

use crate::changelog::{self, Entry, Log};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub message: String,
    pub hunks: Vec<String>,
}

/// `log`: the answer may hold an entry for the changelog too.
fn tool(log: bool) -> ToolDef {
    let mut t = ToolDef {
        name: "propose_commits".into(),
        description: "The commits these changes make, in order: each a message and the hunks (by id) it takes.".into(),
        parameters: json!({"type": "object", "properties": {"groups": {"type": "array", "items": {"type": "object", "properties": {
            "message": {"type": "string", "description": "The subject (under 72 characters, in the repository's style), a blank line, and a body saying why."},
            "hunks": {"type": "array", "items": {"type": "string"}, "description": "The ids of the hunks this commit takes."}
        }, "required": ["message", "hunks"]}}}, "required": ["groups"]}),
    };
    if log {
        t.parameters["properties"]["changelog"] = changelog::property();
    }
    t
}

/// The most an answer may be, in tokens, and what the first asking with thinking off may be: a base and a share for
/// each hunk.
const MOST_TOKENS: u32 = 4000;
const BASE_TOKENS: u32 = 800;
const HUNK_TOKENS: u32 = 40;
/// What an entry for the changelog adds to it.
const ENTRY_TOKENS: u32 = 200;

/// Every hunk in exactly one group, only hunks there are, each message with a subject under 72 characters.
pub fn check(groups: &[Group], hunks: &[Hunk]) -> Result<(), String> {
    if groups.is_empty() {
        return Err("no group was given".into());
    }
    let mut seen: Vec<&str> = Vec::new();
    for g in groups {
        let subject = g.message.lines().next().unwrap_or("").trim();
        if subject.is_empty() {
            return Err("a group has no message".into());
        }
        if subject.chars().count() > 72 {
            return Err(format!("the subject \"{subject}\" is longer than 72 characters"));
        }
        if g.hunks.is_empty() {
            return Err(format!("\"{subject}\" takes no hunk"));
        }
        for id in &g.hunks {
            if !hunks.iter().any(|h| h.id == *id) {
                return Err(format!("there is no hunk {id}"));
            }
            if seen.contains(&id.as_str()) {
                return Err(format!("{id} is in two groups"));
            }
            seen.push(id);
        }
    }
    let left: Vec<&str> = hunks.iter().map(|h| h.id.as_str()).filter(|id| !seen.contains(id)).collect();
    if !left.is_empty() {
        return Err(format!("{} not in any group", left.join(", ")));
    }
    Ok(())
}

fn groups_of(v: &Value) -> Vec<Group> {
    v.get("groups")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|g| Group {
                    message: g.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                    hunks: g
                        .get("hunks")
                        .and_then(Value::as_array)
                        .map(|h| h.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The model's commits for `hunks`, checked; else (asked twice) one commit of them all. With `log`, the changelog the
/// project keeps, one entry for it is asked for in the same request, and given when the model wrote one.
pub async fn propose(
    gateway: &Gateway,
    model: &str,
    hunks: &[Hunk],
    subjects: &[String],
    what: &str,
    log: Option<&Log>,
) -> (Vec<Group>, Option<Entry>) {
    let mut messages = vec![
        Message::system(
            "You group a change into commits, as a careful engineer would: one commit for each thing done (a fix, a feature, a refactoring, its tests with it), in an order that builds. Write each message in the repository's own style (its last subjects show it: Conventional Commits or not): a subject under 72 characters, a blank line, and a body that says why, not what the diff shows. Answer with one propose_commits call; every hunk goes in exactly one group.",
        ),
        Message::user(format!(
            "{what}\n\nThe repository's last subjects:\n{}{}\n\nThe hunks:\n\n{}",
            if subjects.is_empty() {
                "(none yet)".to_string()
            } else {
                subjects.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")
            },
            log.map(|l| format!("\n\n{}", l.ask())).unwrap_or_default(),
            ca_tools::commits::shown(hunks, 60_000)
        )),
    ];
    // With thinking off the answer is the call alone, so less room is enough; where the model may think, which counts
    // against the cap, it has all of it.
    let mut first = Request { model: model.to_string(), what: Some("commits"), ..Default::default() };
    let routed = gateway.router.resolve(&mut first);
    let off = gateway.thinking_off_works(&first.model);
    let thinking = routed.unwrap_or(if off { Thinking::Off } else { Thinking::Default });
    let off = off && thinking == Thinking::Off;
    let mut cap = if off {
        u32::try_from(hunks.len())
            .unwrap_or(u32::MAX)
            .saturating_mul(HUNK_TOKENS)
            .saturating_add(BASE_TOKENS + if log.is_some() { ENTRY_TOKENS } else { 0 })
            .min(MOST_TOKENS)
    } else {
        MOST_TOKENS
    };
    let mut best: Option<String> = None;
    let mut entry: Option<Entry> = None;
    let mut asked = 0;
    while asked < 2 {
        let ask = Request {
            messages: messages.clone(),
            tools: vec![tool(log.is_some())],
            thinking: thinking.clone(),
            max_tokens: Some(cap),
            ..first.clone()
        };
        let Ok(c) = gateway.complete(&ask, &mut ca_llm::Quiet).await else { break };
        // Cut at the short cap: asked again as it was with all the room, which is not one of the two askings. Nothing
        // of the cut answer is used or sent back: its arguments are broken, and mending them can close a message in
        // the middle into a proposal that holds.
        if c.finish == Finish::Length && cap < MOST_TOKENS {
            cap = MOST_TOKENS;
            continue;
        }
        asked += 1;
        let args = c
            .message
            .tool_calls
            .iter()
            .find(|t| t.name == "propose_commits")
            .and_then(|t| crate::mend::parse_args(&t.arguments, &mut vec![]).ok())
            .or_else(|| serde_json::from_str::<Value>(c.message.content.trim().trim_matches('`')).ok());
        let groups = args.as_ref().map(groups_of).unwrap_or_default();
        if let Some(g) = groups.first() {
            best.get_or_insert_with(|| g.message.clone());
        }
        if log.is_some() {
            entry = args.as_ref().and_then(changelog::entry_of).or(entry);
        }
        match check(&groups, hunks) {
            Ok(()) => return (groups, entry),
            Err(why) => {
                messages.push(c.message.clone());
                for t in &c.message.tool_calls {
                    messages.push(Message::tool(t.id.clone(), format!("Not taken: {why}.")));
                }
                messages.push(Message::user(format!(
                    "That proposal does not hold: {why}. Propose again, every hunk in exactly one group."
                )));
            }
        }
    }
    let message = best
        .filter(|m| m.lines().next().is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 72))
        .unwrap_or_else(|| "chore: the changes of a Code Arena session".into());
    (vec![Group { message, hunks: hunks.iter().map(|h| h.id.clone()).collect() }], entry)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ca_core::Secret;
    use ca_llm::providers::Provider;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn hunk(id: &str) -> Hunk {
        Hunk { id: id.into(), file: "a".into(), header: String::new(), body: String::new(), whole_file: false }
    }

    #[test]
    fn a_proposal_holds_only_with_every_hunk_once() {
        let hs = vec![hunk("h1"), hunk("h2")];
        let g = |m: &str, h: &[&str]| Group { message: m.into(), hunks: h.iter().map(|s| s.to_string()).collect() };
        assert!(check(&[g("fix: a", &["h1"]), g("feat: b", &["h2"])], &hs).is_ok());
        assert!(check(&[g("fix: a", &["h1"])], &hs).expect_err("left").contains("h2 not in any group"));
        assert!(check(&[g("fix: a", &["h1", "h2"]), g("x", &["h2"])], &hs).expect_err("twice").contains("two groups"));
        assert!(check(&[g("fix: a", &["h9"])], &hs).is_err());
        assert!(check(&[g(&"x".repeat(80), &["h1", "h2"])], &hs).expect_err("long").contains("72"));
    }

    /// A `propose_commits` call with these arguments, ended as `finish` says.
    fn answer(arguments: &str, finish: &str) -> String {
        let event = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "propose_commits", "arguments": arguments}}]}, "finish_reason": finish}]});
        format!("data: {event}\n\ndata: [DONE]\n\n")
    }

    const TWO: &str = r#"{"groups":[{"message":"fix: a","hunks":["h1"]},{"message":"feat: b","hunks":["h2"]}]}"#;

    /// What is proposed for `hunks` hunks when the model's answers are `answers` (the last one again after them),
    /// and the requests made. With `provider`, the model is one of a provider of OpenAI's kind.
    async fn proposed(answers: Vec<String>, hunks: usize, provider: bool) -> (Vec<Group>, Vec<Value>) {
        let ((groups, entry), seen) = proposed_with(answers, hunks, provider, None).await;
        assert_eq!(entry, None);
        (groups, seen)
    }

    async fn proposed_with(
        answers: Vec<String>,
        hunks: usize,
        provider: bool,
        log: Option<&Log>,
    ) -> ((Vec<Group>, Option<Entry>), Vec<Value>) {
        struct Script(Vec<String>, Arc<Mutex<Vec<Value>>>);
        impl wiremock::Respond for Script {
            fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
                let mut seen = self.1.lock().expect("seen");
                seen.push(serde_json::from_slice(&r.body).expect("json"));
                let at = (seen.len() - 1).min(self.0.len() - 1);
                ResponseTemplate::new(200).set_body_string(self.0[at].clone())
            }
        }
        let server = MockServer::start().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(Script(answers, seen.clone()))
            .mount(&server)
            .await;
        let mut gateway = Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw");
        let mut model = "m";
        if provider {
            let p = Provider::parse("local", &json!({"kind": "openai", "url": server.uri()})).expect("provider");
            gateway.set_providers(vec![(p, Secret::new("sk-local"))]);
            model = "local:m";
        }
        let hs: Vec<Hunk> = (1..=hunks).map(|n| hunk(&format!("h{n}"))).collect();
        let groups = propose(&gateway, model, &hs, &[], "Group them.", log).await;
        let seen = seen.lock().expect("seen").clone();
        (groups, seen)
    }

    fn messages(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|g| g.message.as_str()).collect()
    }

    #[tokio::test]
    async fn the_commits_are_asked_without_thinking_and_with_room_by_the_hunks() {
        let (groups, seen) = proposed(vec![answer(TWO, "tool_calls")], 2, false).await;
        assert_eq!(messages(&groups), ["fix: a", "feat: b"]);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["chat_template_kwargs"], json!({"enable_thinking": false}));
        assert_eq!(seen[0]["max_tokens"], 880);
        // Never more room than before.
        let (_, seen) = proposed(vec![answer(TWO, "tool_calls")], 200, false).await;
        assert_eq!(seen[0]["max_tokens"], 4000);
    }

    #[tokio::test]
    async fn a_proposal_cut_at_the_short_cap_is_asked_again_as_it_was_with_more_room() {
        // The second is cut inside its last message, which mending closes into a proposal that holds.
        let mends =
            r#"{"groups":[{"hunks":["h1"],"message":"fix: a"},{"hunks":["h2"],"message":"feat: b\n\nBecause the"#;
        for cut in [r#"{"groups":[{"message":"fix: a","hu"#, mends] {
            let (groups, seen) = proposed(vec![answer(cut, "length"), answer(TWO, "tool_calls")], 2, false).await;
            assert_eq!(messages(&groups), ["fix: a", "feat: b"], "{cut}");
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0]["messages"], seen[1]["messages"], "nothing of the cut answer is sent back");
            assert_eq!((&seen[0]["max_tokens"], &seen[1]["max_tokens"]), (&880.into(), &4000.into()));
            assert_eq!(seen[0]["chat_template_kwargs"], seen[1]["chat_template_kwargs"]);
        }
    }

    #[tokio::test]
    async fn a_cut_at_the_short_cap_does_not_take_one_of_the_two_askings() {
        let short = r#"{"groups":[{"message":"fix: a","hunks":["h1"]}]}"#;
        let (groups, seen) =
            proposed(vec![answer("{", "length"), answer(short, "tool_calls"), answer(TWO, "tool_calls")], 2, false)
                .await;
        assert_eq!(messages(&groups), ["fix: a", "feat: b"]);
        assert_eq!(seen.len(), 3);
        assert!(seen[2]["messages"].to_string().contains("does not hold"));
        // Cut every time: it ends, with one commit of everything.
        let (groups, seen) = proposed(vec![answer("{", "length")], 2, false).await;
        assert_eq!(seen.len(), 3);
        assert_eq!(messages(&groups), ["chore: the changes of a Code Arena session"]);
        assert_eq!(groups[0].hunks, ["h1", "h2"]);
    }

    #[tokio::test]
    async fn a_whole_proposal_that_does_not_hold_is_answered_with_why() {
        let short = r#"{"groups":[{"message":"fix: a","hunks":["h1"]}]}"#;
        let (_, seen) = proposed(vec![answer(short, "tool_calls"), answer(TWO, "tool_calls")], 2, false).await;
        assert_eq!(seen.len(), 2);
        assert!(seen[1]["messages"].to_string().contains("That proposal does not hold: h2 not in any group"));
        assert_eq!(seen[0]["max_tokens"], seen[1]["max_tokens"]);
    }

    #[tokio::test]
    async fn a_providers_commits_keep_their_room() {
        let (_, seen) = proposed(vec![answer(TWO, "tool_calls")], 2, true).await;
        assert_eq!(seen[0]["max_tokens"], 4000);
        assert!(seen[0].get("chat_template_kwargs").is_none(), "{}", seen[0]);
    }

    #[tokio::test]
    async fn a_changelogs_entry_is_asked_for_in_the_same_request_and_only_where_there_is_one() {
        let log = Log::of("CHANGELOG.md", "## Unreleased\n\n### Added\n\n- A list.\n", &[]).expect("log");
        let with = r#"{"groups":[{"message":"fix: a","hunks":["h1"]},{"message":"feat: b","hunks":["h2"]}],"changelog":{"section":"Added","entry":"- A search."}}"#;
        let ((groups, entry), seen) = proposed_with(vec![answer(with, "tool_calls")], 2, false, Some(&log)).await;
        assert_eq!((groups.len(), seen.len()), (2, 1));
        assert_eq!(entry, Some(Entry { section: "Added".into(), text: "A search.".into() }));
        assert_eq!(seen[0]["max_tokens"], 1080);
        let asked = seen[0].to_string();
        assert!(asked.contains("- A list.") && asked.contains("changelog"), "{asked}");
        // None written: none offered. No changelog: nothing of it is asked, and one written all the same is not taken.
        let ((_, entry), _) = proposed_with(vec![answer(TWO, "tool_calls")], 2, false, Some(&log)).await;
        assert_eq!(entry, None);
        let (_, seen) = proposed(vec![answer(with, "tool_calls")], 2, false).await;
        assert!(!seen[0].to_string().contains("changelog"), "{}", seen[0]);
    }
}
