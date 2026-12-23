//! What is remembered, for the Memory view: listed, kept, forgotten.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn). The work is `ca_memory`'s, as `/memory` and `/remember`
//! do it in the terminal: Arena's memory when it answered at the session's start, else the files on this machine.
//!
//! Messages, all answered while a turn runs too:
//! - `memory{key?}` [T]: answered by `memory{key, online, signed_in, denied, project, notebook, items: [{n, text,
//!   kind, where, pinned, own}]}`. `n` is the number `/memory` gives it; `where` is person, project or company;
//!   `notebook` is the project's long memory (`.remember/MEMORY.md`) while it is kept and the file is there.
//! - `memory_remember{text, project}` [T]: a `notice{text, of, error?}` ("Remembered for this project, in Arena."
//!   or "Remembered already.", or why not; `of` is the message answered, `error` is true for why not), then
//!   `memory` again.
//! - `memory_search{q, key?}` [T]: answered by `memory` as above with `q` and only the items that bear on it, best
//!   first, each with its `n` in the whole list.
//! - `memory_update{id, text}` [T]: a `notice{text, of, error?}` (what was updated, or why not), then `memory` again.
//!   `id` is an item's optional `id` (with `updated`, when they are known).
//! - `memory_forget{n, text?}` [T]: a `notice{text, of, error?}` (what was forgotten, or why not), then `memory`
//!   again. With `text`, the memory at `n` must still be that one: the list may have changed since the view drew it.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Shared, TurnEnd, kind, say, send};
use crate::session::Prepared;

/// The most characters a memory kept from the view has (the view stops there too).
const MOST: usize = 500;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("memory", Rule::Turn),
        ("memory_remember", Rule::Turn),
        ("memory_forget", Rule::Turn),
        ("memory_search", Rule::Turn),
        ("memory_update", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        follow_setting(sh);
    }

    /// The model is the turn's: a capture of the turn before ends.
    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        ctx.p.memory.end_capture();
        apply(&ctx.p.memory, &ctx.sh.settings, ctx.p.agent.window.size);
    }

    /// What the turn taught, kept in `.remember/` in the background, and told in one line.
    async fn after_turn(ctx: &mut Ctx<'_>, end: &TurnEnd) {
        if let Some(o) = end.outcome.as_ref().filter(|_| !end.stopped && end.error.is_none()) {
            let out = ctx.sh.out.clone();
            capture_after(ctx.p, &end.message, o, move |line| say(&out, &line));
        }
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "memory" => {
                follow_setting(sh);
                send(&sh.out, listed(sh, &m["key"]))
            }
            "memory_remember" => {
                let (sh, text, project) =
                    (sh.clone(), m["text"].as_str().unwrap_or("").to_string(), m["project"].as_bool());
                tokio::spawn(async move {
                    let said = if text.trim().chars().count() > MOST {
                        Err(format!("A memory is at most {MOST} characters."))
                    } else {
                        sh.memory.remember(project != Some(true), &text, "fact").await.map(remembered)
                    };
                    send(&sh.out, notice("memory_remember", said));
                    send(&sh.out, listed(&sh, &Value::Null));
                });
            }
            "memory_forget" => {
                let n = m["n"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
                let (sh, text) = (sh.clone(), m["text"].as_str().map(str::to_string));
                tokio::spawn(async move {
                    let texts: Vec<String> = sh.memory.items().into_iter().map(|i| i.text).collect();
                    let said = match still(&texts, n, text.as_deref()) {
                        Err(e) => Err(e),
                        Ok(()) => sh.memory.forget(n).await.map(|t| format!("Forgot: {t}")),
                    };
                    send(&sh.out, notice("memory_forget", said));
                    send(&sh.out, listed(&sh, &Value::Null));
                });
            }
            "memory_search" => {
                follow_setting(sh);
                let q = m["q"].as_str().unwrap_or("").to_string();
                send(&sh.out, searched(sh, &q, &m["key"]));
            }
            "memory_update" => {
                let (sh, id, text) = (
                    sh.clone(),
                    m["id"].as_str().unwrap_or("").to_string(),
                    m["text"].as_str().unwrap_or("").to_string(),
                );
                tokio::spawn(async move {
                    let said = if text.trim().chars().count() > MOST {
                        Err(format!("A memory is at most {MOST} characters."))
                    } else {
                        sh.memory.update_by_person(&id, &text).await
                    };
                    send(&sh.out, notice("memory_update", said));
                    send(&sh.out, listed(&sh, &Value::Null));
                });
            }
            _ => return false,
        }
        true
    }
}

/// What the capture is given of a turn that ended: the person's words in it (the message the model was sent, and any
/// the person added while it ran), the model's last words, the files it wrote and its tool calls.
fn turn_of(p: &Prepared, message: &str, out: &ca_agent::TurnOutcome) -> ca_memory::auto::Turn {
    let h = &p.agent.history;
    let person = |i: usize| h[i].role == ca_llm::Role::User && !p.agent.notes.get(i).copied().unwrap_or(false);
    let from = (0..h.len()).rev().find(|&i| person(i) && h[i].content == message);
    let persons = match from {
        Some(f) => (f..h.len()).filter(|&i| person(i)).map(|i| h[i].content.clone()).collect(),
        None => vec![message.to_string()],
    };
    ca_memory::auto::Turn {
        persons,
        answer: out.answer.clone(),
        wrote: out.wrote.iter().map(|f| p.agent.ctx.workspace.display(f)).collect(),
        tool_calls: out.tool_calls,
        window: p.agent.window.size,
    }
}

/// Has the memory keep what a turn that ended taught (`ca_memory::auto`), in the background: `said` is told the one
/// line when something was kept. Never in a one-shot run (`-p`), which does not come here.
pub fn capture_after(
    p: &Prepared,
    message: &str,
    out: &ca_agent::TurnOutcome,
    said: impl FnOnce(String) + Send + 'static,
) {
    // Most of its words are a log that strangers wrote: nothing is kept from them.
    // And a merge's conflicts are of this one time.
    if crate::pr_watch::is_of_a_failure(p, message) || crate::conflicts::is_of_one(p, message) {
        return;
    }
    p.memory.capture_later(p.agent.gateway.clone(), p.agent.model.clone(), turn_of(p, message, out), said);
}

/// What recall reads of `.remember/` follows the setting `memory.project`, as the prompt's part does. The list the view
/// shows is the memory's own: what Arena answered after the start is in it when the view is next opened.
fn follow_setting(sh: &Shared) {
    apply(&sh.memory, &sh.settings, sh.memory.limits().window_tokens);
}

/// What the settings say of memory, given to the memory: whether `.remember/` is read, and how much the prompt and each
/// message may carry (within what the model's window of `window_tokens` allows; 0 when it is not known).
pub fn apply(memory: &ca_memory::Memory, settings: &ca_settings::Settings, window_tokens: u64) {
    memory.set_project_memory(settings.bool(&ca_settings::schema::PROJECT_MEMORY));
    let size = |v: i64, default: usize| usize::try_from(v).unwrap_or(default);
    memory.set_limits(ca_memory::Limits {
        index_chars: size(settings.integer(&ca_settings::schema::MEMORY_INDEX_CHARS), ca_memory::project::PROMPT_CHARS),
        recall_chars: size(settings.integer(&ca_settings::schema::MEMORY_RECALL_CHARS), 1_500),
        recall_count: size(settings.integer(&ca_settings::schema::MEMORY_RECALL_COUNT), 5),
        window_tokens,
    });
}

/// The `memory` reply.
fn listed(sh: &Shared, key: &Value) -> Value {
    let mem = &sh.memory;
    let kept = sh.settings.bool(&ca_settings::schema::PROJECT_MEMORY);
    let main = ca_memory::project::file_of(&mem.root, None).ok().filter(|f| kept && f.is_file());
    let folder = std::path::Path::new(&sh.folder);
    let notebook =
        main.map(|f| f.strip_prefix(folder).map(|r| r.to_path_buf()).unwrap_or(f).to_string_lossy().replace('\\', "/"));
    let denied = mem.denied();
    let mut v = json!({
        "type": "memory",
        "online": mem.online(),
        "signed_in": mem.arena().is_some(),
        "denied": denied,
        "project": mem.project_key,
        "notebook": notebook,
        "items": if denied { Vec::new() } else { items_of(&mem.items()) },
    });
    if !key.is_null() {
        v["key"] = key.clone();
    }
    v
}

/// The `memory` reply to a search: the items that bear on `q`, each with the number it has in the whole list (so that
/// `memory_forget{n}` still names it), best first, and `q` said back.
fn searched(sh: &Shared, q: &str, key: &Value) -> Value {
    let mut v = listed(sh, key);
    if let Some(all) = v["items"].as_array() {
        v["items"] = json!(bearing_on(all, q, chrono::Local::now().date_naive()));
    }
    v["q"] = json!(q);
    v
}

/// The items that bear on `q`, best first, at most 30 (a blank `q` leaves the list as it is).
fn bearing_on(all: &[Value], q: &str, today: chrono::NaiveDate) -> Vec<Value> {
    if q.trim().is_empty() {
        return all.to_vec();
    }
    let texts: Vec<String> = all.iter().map(|i| i["text"].as_str().unwrap_or("").to_string()).collect();
    ca_memory::local::rank_texts(q, &texts, today).into_iter().take(30).map(|i| all[i].clone()).collect()
}

/// The items as the reply says them, numbered from 1 in `/memory`'s order.
fn items_of(items: &[ca_memory::Item]) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut v =
                json!({"n": i + 1, "text": m.text, "kind": m.kind, "where": m.scope, "pinned": m.pinned, "own": m.own});
            // Optional, for a client that changes one by its id (`memory_update`).
            if let Some(id) = &m.id {
                v["id"] = json!(id);
            }
            if let Some(u) = &m.updated {
                v["updated"] = json!(u);
            }
            v
        })
        .collect()
}

/// The notice that answers a request: what was done, or why not.
fn notice(of: &str, said: Result<String, String>) -> Value {
    match said {
        Ok(text) => json!({"type": "notice", "text": text, "of": of}),
        Err(text) => json!({"type": "notice", "text": text, "of": of, "error": true}),
    }
}

/// What remembering says: where it went, or that it was there already.
fn remembered((new, place): (bool, String)) -> String {
    if new { format!("Remembered {place}.") } else { "Remembered already.".into() }
}

/// Whether the memory at `n` (from 1) is still the one the view showed.
fn still(texts: &[String], n: usize, text: Option<&str>) -> Result<(), String> {
    match (texts.get(n.wrapping_sub(1)), text) {
        (None, _) => Err(format!("There is no memory {n}: the list changed. It is shown again.")),
        (Some(t), Some(want)) if t != want => Err("The list changed since it was shown: it is shown again.".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str, scope: &str, own: bool) -> ca_memory::Item {
        ca_memory::Item {
            text: text.into(),
            scope: scope.into(),
            kind: "fact".into(),
            pinned: scope == "company",
            own,
            ..Default::default()
        }
    }

    #[test]
    fn items_are_numbered_as_memory_lists_them() {
        let v = items_of(&[item("tabs", "person", true), item("no friday deploys", "company", false)]);
        assert_eq!(
            v[1],
            json!({"n": 2, "text": "no friday deploys", "kind": "fact", "where": "company", "pinned": true, "own": false})
        );
        assert_eq!(v[0]["n"], 1);
    }

    #[test]
    fn a_forget_is_refused_when_the_list_changed() {
        let texts = vec!["a".to_string(), "b".to_string()];
        assert_eq!(still(&texts, 2, Some("b")), Ok(()));
        assert_eq!(still(&texts, 2, None), Ok(()));
        assert!(still(&texts, 1, Some("b")).is_err());
        assert!(still(&texts, 3, None).is_err());
        assert!(still(&texts, 0, None).is_err());
    }

    #[test]
    fn a_search_keeps_the_numbers_and_the_optional_fields_are_only_there_when_known() {
        let mut with_id = item("Deploys go through staging", "project", true);
        with_id.id = Some("m7".into());
        with_id.updated = Some("2026-12-01".into());
        let v = items_of(&[item("Answers in short sentences", "person", true), with_id]);
        assert!(v[0].get("id").is_none() && v[0].get("updated").is_none());
        assert_eq!(v[1]["id"], "m7");
        assert_eq!(v[1]["updated"], "2026-12-01");
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).expect("day");
        let found = bearing_on(&v, "how do deploys go to staging", today);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["n"], 2, "the number in the whole list");
        assert_eq!(bearing_on(&v, "  ", today).len(), 2);
        assert!(bearing_on(&v, "kubernetes", today).is_empty());
    }

    #[test]
    fn the_messages_of_the_view_are_all_declared() {
        let names: Vec<&str> = Here::MESSAGES.iter().map(|(n, _)| *n).collect();
        for n in ["memory", "memory_remember", "memory_forget", "memory_search", "memory_update"] {
            assert!(names.contains(&n), "{n}");
        }
    }

    #[test]
    fn remembering_says_where_or_already() {
        assert_eq!(remembered((true, "for this project, in Arena".into())), "Remembered for this project, in Arena.");
        assert_eq!(remembered((false, "x".into())), "Remembered already.");
    }
}
