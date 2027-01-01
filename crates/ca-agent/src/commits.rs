//! The model proposes commits: given the changes by hunk (with ids) and the repository's last subjects (its style), it
//! answers with one `propose_commits` call: groups, each a message (a subject under 72 characters and a body saying
//! why) and its hunks. Every hunk must be in exactly one group; a proposal that is not is asked once more with why,
//! and failing again, the changes are committed by area with messages of Code Arena's own.
//!
//! The model decides when and how by two skills, `when-to-commit` and `commit-message`, which it loads with the `skill`
//! tool in this step (a project's or your skill of the same name wins over the built-in one). Whatever it does, the
//! guards here hold: no secret or build output goes in, a message is never the person's words, carries no trailer,
//! and is short and imperative-ish; a single group that mixes areas is split by area.

use ca_llm::{Finish, Gateway, Message, Request, Thinking, ToolDef};
use ca_tools::commits::Hunk;
use serde_json::{Value, json};

use crate::changelog::{self, Entry, Log};
use crate::library::Source;

/// The skills the commit step offers the model, by name.
pub const SKILLS: [&str; 2] = ["when-to-commit", "commit-message"];

/// What the guards check a proposal against.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// What the person said (their messages of the session): no message is, or holds, any of it.
    pub prompts: Vec<String>,
    /// A `Co-Authored-By` trailer is allowed (the person's settings ask for it).
    pub trailer: bool,
}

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
#[allow(clippy::too_many_arguments)]
pub async fn propose(
    gateway: &Gateway,
    model: &str,
    hunks: &[Hunk],
    subjects: &[String],
    what: &str,
    log: Option<&Log>,
    sources: &[Source],
    rules: &Rules,
) -> (Vec<Group>, Option<Entry>) {
    let mut messages = vec![
        Message::system(
            "You group a change into commits, as a careful engineer would: one commit for each thing done (a fix, a feature, a refactoring, its tests with it), in an order that builds. First load the skills `when-to-commit` and `commit-message` with the skill tool and follow them. Write each message in the repository's own style (its last subjects show it: Conventional Commits or not): a subject under 72 characters, in the imperative, a blank line, and a body that says what and why, not what the diff shows. Describe the change, never the person's request or the chat. No trailer. Answer with one propose_commits call; every hunk goes in exactly one group.",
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
    let mut loads = 0;
    while asked < 2 {
        let ask = Request {
            messages: messages.clone(),
            tools: vec![tool(log.is_some()), skill_def()],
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
        // The skills it chose to load are given it; that is not an asking.
        let wanted: Vec<_> = c.message.tool_calls.iter().filter(|t| t.name == "skill").collect();
        if !wanted.is_empty() && !c.message.tool_calls.iter().any(|t| t.name == "propose_commits") && loads < 4 {
            loads += 1;
            messages.push(c.message.clone());
            for t in wanted {
                messages.push(Message::tool(t.id.clone(), skill_answer(sources, &t.arguments)));
            }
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
        match check(&groups, hunks).and_then(|()| check_style(&groups, rules)) {
            Ok(()) => return (split_by_area(groups, hunks), entry),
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
    // Asked twice and not held: the changes by area, each with a message of Code Arena's own, or (one area) the
    // model's best subject when it passes the guards.
    let all = Group { message: String::new(), hunks: hunks.iter().map(|h| h.id.clone()).collect() };
    let mut groups = split_areas(&all, hunks);
    if let ([g], Some(m)) = (groups.as_mut_slice(), best) {
        let tried = [Group { message: m.clone(), hunks: g.hunks.clone() }];
        if check_style(&tried, rules).is_ok() {
            g.message = m;
        }
    }
    (groups, entry)
}

fn skill_def() -> ToolDef {
    ToolDef {
        name: "skill".into(),
        description: "Loads a skill's instructions by name: when-to-commit (whether and how to split) or commit-message (how to write each message).".into(),
        parameters: json!({"type": "object", "properties": {"name": {"type": "string", "enum": SKILLS}}, "required": ["name"]}),
    }
}

/// A skill's text as the model asked for it: the project's or yours where there is one of the name, else the built-in.
fn skill_answer(sources: &[Source], arguments: &str) -> String {
    let name = serde_json::from_str::<Value>(arguments)
        .ok()
        .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    if !SKILLS.contains(&name.as_str()) {
        return format!("Only {} can be loaded in this step.", SKILLS.join(" and "));
    }
    skill_text(sources, &name).unwrap_or_else(|| format!("No skill named {name}."))
}

/// The text of a commit skill: a skill of the name in the sources (the project's first, so it wins), else the
/// built-in one.
pub fn skill_text(sources: &[Source], name: &str) -> Option<String> {
    let lib = crate::library::load(sources);
    let (text, dir) = match lib.skills.iter().find(|k| k.name == name) {
        Some(k) => (std::fs::read_to_string(&k.path).ok()?, k.path.parent()?.to_path_buf()),
        None => (crate::builtin_skills::ALL.iter().find(|(n, _)| *n == name)?.1.to_string(), std::path::PathBuf::new()),
    };
    let params = crate::skill_expand::parse_params(&text);
    let (_, body) = crate::library::front_matter(&text);
    Some(crate::skill_expand::expand_skill(body.trim(), &params, "", &dir))
}

/// Where a change lives: `crates/NAME`, `packages/NAME`…, else its top folder, else the project's root.
fn area(file: &str) -> String {
    let mut parts = file.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a @ ("crates" | "packages" | "apps" | "libs" | "services" | "modules")), Some(b), Some(_)) => {
            format!("{a}/{b}")
        }
        (Some(a), Some(_), Some(_)) | (Some(a), Some(_), None) if !a.is_empty() => a.to_string(),
        _ => String::new(),
    }
}

/// Files that go with the code they describe or test, so they do not make an area of their own.
fn companion(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    lower.starts_with("docs/")
        || lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with(".md")
        || lower == "cargo.lock"
        || lower.ends_with("package-lock.json")
}

/// The short name an area commits under: `crates/ca-agent` is `ca-agent`.
fn scope(area: &str) -> &str {
    area.rsplit('/').next().unwrap_or(area)
}

/// A group of changes that mixes areas, as one group for each area (the docs and tests with the first).
fn split_areas(g: &Group, hunks: &[Hunk]) -> Vec<Group> {
    let file_of = |id: &str| hunks.iter().find(|h| h.id == id).map(|h| h.file.as_str()).unwrap_or("");
    let mut areas: Vec<String> = Vec::new();
    for id in &g.hunks {
        let f = file_of(id);
        if !companion(f) {
            let a = area(f);
            if !areas.contains(&a) {
                areas.push(a);
            }
        }
    }
    if areas.is_empty() {
        areas.push(g.hunks.first().map(|id| area(file_of(id))).unwrap_or_default());
    }
    let mut parts: Vec<Group> = areas
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let message = if g.message.is_empty() || i > 0 {
                if a.is_empty() {
                    "chore: update project files".to_string()
                } else {
                    format!("chore({}): update {}", scope(a), scope(a))
                }
            } else {
                g.message.clone()
            };
            Group { message, hunks: vec![] }
        })
        .collect();
    for id in &g.hunks {
        let f = file_of(id);
        let at = if companion(f) { 0 } else { areas.iter().position(|a| *a == area(f)).unwrap_or(0) };
        parts[at].hunks.push(id.clone());
    }
    parts.retain(|p| !p.hunks.is_empty());
    parts
}

/// A proposal of one commit that mixes areas is several commits. A proposal of several is the model's own grouping
/// (a change across crates may be one unit), and is kept.
pub fn split_by_area(groups: Vec<Group>, hunks: &[Hunk]) -> Vec<Group> {
    match groups.as_slice() {
        [g] => split_areas(g, hunks),
        _ => groups,
    }
}

/// Why a file may never go in a commit made for the person: a secret, or build output.
pub fn unfit(file: &str) -> Option<&'static str> {
    let lower = file.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let dirs: Vec<&str> = lower.split('/').collect();
    let dir = |d: &str| dirs.len() > 1 && dirs[..dirs.len() - 1].contains(&d);
    let secret = name == ".env"
        || (name.starts_with(".env.")
            && !name.ends_with(".example")
            && !name.ends_with(".sample")
            && !name.ends_with(".template"))
        || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"].iter().any(|e| name.ends_with(e))
        || [
            "id_rsa",
            "id_dsa",
            "id_ecdsa",
            "id_ed25519",
            "credentials",
            "credentials.json",
            ".npmrc",
            ".netrc",
            ".pgpass",
        ]
        .contains(&name)
        || name.starts_with("secrets.")
        || dir(".ssh")
        || dir(".aws");
    if secret {
        return Some("a secret");
    }
    let build =
        ["target", "node_modules", "dist", "build", "__pycache__", ".next", ".gradle", "coverage", ".venv", ".cache"]
            .iter()
            .any(|d| dir(d))
            || [".log", ".pyc", ".o", ".class", ".tmp", ".swp"].iter().any(|e| name.ends_with(e))
            || name == ".ds_store";
    build.then_some("build output")
}

/// The hunks that may go in a commit, and the files left out with why.
pub fn keep_fit(hunks: Vec<Hunk>) -> (Vec<Hunk>, Vec<String>) {
    let mut left = Vec::new();
    let kept = hunks
        .into_iter()
        .filter(|h| match unfit(&h.file) {
            Some(why) => {
                let said = format!("{} ({why})", h.file);
                if !left.contains(&said) {
                    left.push(said);
                }
                false
            }
            None => true,
        })
        .collect();
    (kept, left)
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    for w in text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// The subject without its Conventional Commits `type(scope)!:`.
fn bare_subject(subject: &str) -> &str {
    match subject.split_once(':') {
        Some((head, rest))
            if !head.contains(' ') && head.chars().all(|c| c.is_alphanumeric() || "()!/-_,".contains(c)) =>
        {
            rest.trim()
        }
        _ => subject.trim(),
    }
}

/// The message style Code Arena holds every commit to, whatever the model wrote: a subject of at most 72 characters
/// that is not a past or continuous verb (imperative-ish), not the person's words, and no trailer or mark of an
/// assistant unless the settings ask.
pub fn check_style(groups: &[Group], rules: &Rules) -> Result<(), String> {
    const OK_ED: [&str; 8] = ["embed", "speed", "feed", "need", "seed", "proceed", "succeed", "exceed"];
    let prompts: Vec<String> = rules.prompts.iter().map(|p| plain(p)).filter(|p| p.chars().count() >= 12).collect();
    for g in groups {
        let subject = g.message.lines().next().unwrap_or("").trim();
        if subject.chars().count() > 72 {
            return Err(format!("the subject \"{subject}\" is longer than 72 characters"));
        }
        let first = bare_subject(subject).split_whitespace().next().unwrap_or("").to_lowercase();
        let first = first.trim_matches(|c: char| !c.is_alphabetic());
        if first.len() > 4 && (first.ends_with("ed") || first.ends_with("ing")) && !OK_ED.contains(&first) {
            return Err(format!(
                "the subject \"{subject}\" starts with \"{first}\": write it in the imperative (add, fix)"
            ));
        }
        let all = plain(&g.message);
        let subject_plain = plain(subject);
        for p in &prompts {
            let said =
                all.contains(p.as_str()) || (subject_plain.chars().count() >= 12 && p.contains(subject_plain.as_str()));
            if said {
                return Err("the message repeats the person's request: describe the change itself".into());
            }
        }
        for line in g.message.lines() {
            let l = line.trim().to_lowercase();
            let mark = l.starts_with("co-authored-by:")
                || l.starts_with("signed-off-by:")
                || l.starts_with("code-arena-session:")
                || l.contains("generated with")
                || l.contains('\u{1f916}');
            if mark && !(rules.trailer && l.starts_with("co-authored-by:")) {
                return Err(format!("the message holds \"{}\": no trailer or mark of an assistant", line.trim()));
            }
        }
    }
    Ok(())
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
        let groups = propose(&gateway, model, &hs, &[], "Group them.", log, &[], &Rules::default()).await;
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
        assert_eq!(messages(&groups), ["chore: update project files"]);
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

    fn hunk_in(id: &str, file: &str) -> Hunk {
        Hunk { id: id.into(), file: file.into(), header: String::new(), body: String::new(), whole_file: false }
    }

    fn group(m: &str, h: &[&str]) -> Group {
        Group { message: m.into(), hunks: h.iter().map(|s| s.to_string()).collect() }
    }

    fn rules(prompt: &str) -> Rules {
        Rules { prompts: vec![prompt.into()], trailer: false }
    }

    const PROMPT: &str = "Make the search panel remember the last query and fix the crash";

    #[test]
    fn the_prompt_never_makes_a_message() {
        let r = rules(PROMPT);
        let said = [
            "feat: make the search panel remember the last query and fix the crash",
            "fix: panel\n\nMake the search panel remember the last query and fix the crash.",
            "Make the search panel remember the last query and fix the crash",
        ];
        for m in said {
            assert!(check_style(&[group(m, &["h1"])], &r).is_err(), "{m}");
        }
        assert!(
            check_style(&[group("feat(search): keep the last query\n\nThe panel started empty.", &["h1"])], &r).is_ok()
        );
    }

    #[tokio::test]
    async fn a_message_that_is_the_prompt_is_asked_again_and_never_committed() {
        let echo = format!(r#"{{"groups":[{{"message":"{}","hunks":["h1"]}}]}}"#, PROMPT.to_lowercase());
        let fine = r#"{"groups":[{"message":"feat(search): keep the last query","hunks":["h1"]}]}"#;
        let (g, seen) =
            propose_with(vec![answer(&echo, "tool_calls"), answer(fine, "tool_calls")], Rules::default_with(PROMPT))
                .await;
        assert_eq!(messages(&g), ["feat(search): keep the last query"]);
        assert!(seen[1]["messages"].to_string().contains("repeats the person's request"));
        // Twice the prompt: the fallback is Code Arena's own words, never the prompt's.
        let (g, _) = propose_with(vec![answer(&echo, "tool_calls")], Rules::default_with(PROMPT)).await;
        assert_eq!(messages(&g), ["chore: update project files"]);
        assert!(!g[0].message.to_lowercase().contains("search panel"));
    }

    impl Rules {
        fn default_with(prompt: &str) -> Rules {
            rules(prompt)
        }
    }

    async fn propose_with(answers: Vec<String>, rules: Rules) -> (Vec<Group>, Vec<Value>) {
        let server = MockServer::start().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        struct Script(Vec<String>, Arc<Mutex<Vec<Value>>>);
        impl wiremock::Respond for Script {
            fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
                let mut seen = self.1.lock().expect("seen");
                seen.push(serde_json::from_slice(&r.body).expect("json"));
                let at = (seen.len() - 1).min(self.0.len() - 1);
                ResponseTemplate::new(200).set_body_string(self.0[at].clone())
            }
        }
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(Script(answers, seen.clone()))
            .mount(&server)
            .await;
        let gateway = Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw");
        let hs = vec![hunk("h1")];
        let (groups, _) = propose(&gateway, "m", &hs, &[], "Group them.", None, &[], &rules).await;
        let seen = seen.lock().expect("seen").clone();
        (groups, seen)
    }

    #[test]
    fn a_message_has_a_short_imperative_subject_and_no_trailer_unless_the_settings_ask() {
        let none = Rules::default();
        let ok = |m: &str| check_style(&[group(m, &["h1"])], &none).is_ok();
        assert!(ok("feat(agent): add a commit step\n\nWhy: the message was the prompt."));
        assert!(ok("fix: a crash on an empty list"));
        assert!(!ok("feat: added a commit step"));
        assert!(!ok("Adding a commit step"));
        assert!(!ok(&format!("feat: {}", "x".repeat(80))));
        assert!(!ok("feat: add a step\n\nCo-Authored-By: Code Arena <noreply@code-arena.dev>"));
        assert!(!ok("feat: add a step\n\n🤖 Generated with a tool"));
        let asked = Rules { trailer: true, ..Rules::default() };
        assert!(check_style(&[group("feat: add a step\n\nCo-Authored-By: X <x@y.z>", &["h1"])], &asked).is_ok());
    }

    #[test]
    fn one_commit_that_mixes_areas_is_split_and_a_models_own_grouping_is_kept() {
        let hs = vec![
            hunk_in("h1", "crates/ca-agent/src/a.rs"),
            hunk_in("h2", "crates/ca-agent/src/a_tests.rs"),
            hunk_in("h3", "crates/ca-cli/src/b.rs"),
            hunk_in("h4", "docs/plan.md"),
            hunk_in("h5", "web/app.ts"),
        ];
        let all = group("feat: add a commit step", &["h1", "h2", "h3", "h4", "h5"]);
        let split = split_by_area(vec![all.clone()], &hs);
        assert_eq!(split.len(), 3, "{split:?}");
        assert_eq!(split[0].message, "feat: add a commit step");
        assert_eq!(split[0].hunks, ["h1", "h2", "h4"], "the docs go with the first");
        assert_eq!(split[1].message, "chore(ca-cli): update ca-cli");
        assert_eq!(split[1].hunks, ["h3"]);
        assert_eq!(split[2].hunks, ["h5"]);
        // Every hunk in exactly one of them.
        assert!(check(&split, &hs).is_ok());
        let theirs = vec![group("refactor: rename", &["h1", "h3"]), group("docs: plan", &["h2", "h4", "h5"])];
        assert_eq!(split_by_area(theirs.clone(), &hs), theirs);
        // Changes of one area stay one commit.
        assert_eq!(split_by_area(vec![group("fix: a", &["h1", "h2"])], &hs[..2]).len(), 1);
    }

    #[test]
    fn secrets_and_build_output_are_never_committed() {
        for f in [
            ".env",
            "app/.env.production",
            "keys/server.pem",
            "id_rsa",
            "home/.ssh/config",
            "target/debug/x",
            "web/node_modules/a/b.js",
            "run.log",
        ] {
            assert!(unfit(f).is_some(), "{f}");
        }
        for f in [".env.example", "src/environment.rs", "crates/a/src/target.rs", "docs/build-notes.md", "src/dist.rs"]
        {
            assert_eq!(unfit(f), None, "{f}");
        }
        let (kept, left) = keep_fit(vec![hunk_in("h1", "a.rs"), hunk_in("h2", ".env"), hunk_in("h3", ".env")]);
        assert_eq!(kept.len(), 1);
        assert_eq!(left, [".env (a secret)"]);
    }

    #[tokio::test]
    async fn the_model_loads_the_skills_by_the_skill_tool_and_a_projects_skill_wins() {
        // Built in, with no folder of the project's.
        let text = skill_text(&[], "commit-message").expect("built in");
        assert!(text.contains("never copy") || text.contains("Never copy"), "{text}");
        assert!(skill_text(&[], "when-to-commit").expect("built in").contains("Secrets"));
        assert_eq!(skill_text(&[], "no-such"), None);
        // A project's skill of the same name wins.
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join(".code-arena/skills/commit-message");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: commit-message\ndescription: ours\n---\nOur house style: gitmoji.",
        )
        .expect("w");
        let sources = crate::library::sources(d.path(), &d.path().join("config"), None, None, &Default::default());
        assert_eq!(skill_text(&sources, "commit-message").as_deref(), Some("Our house style: gitmoji."));
        // The built-in one is still used for the other.
        assert!(skill_text(&sources, "when-to-commit").expect("built in").contains("Decide"));

        // The model's skill call is answered with the text, and is not one of the two askings.
        let call = |name: &str| {
            let event = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "s1", "function": {"name": "skill", "arguments": json!({"name": name}).to_string()}}]}, "finish_reason": "tool_calls"}]});
            format!("data: {event}\n\ndata: [DONE]\n\n")
        };
        let (g, seen) = propose_with(
            vec![call("commit-message"), answer(r#"{"groups":[{"message":"fix: a","hunks":["h1"]}]}"#, "tool_calls")],
            Rules::default(),
        )
        .await;
        assert_eq!(messages(&g), ["fix: a"]);
        assert_eq!(seen.len(), 2);
        assert!(seen[0]["tools"].to_string().contains("\"skill\""));
        assert!(seen[1]["messages"].to_string().contains("Describe the change itself"), "{}", seen[1]["messages"]);
    }
}
