//! What comes in, taken apart: the page's lines by the page's list, the shell's by the shell's, each given to its part.
//! A line that is not on its list is dropped and counted: the page has no word for a yes, for pairing, for a password or
//! for forgetting. One that is on it and holds words too long for it is dropped too, and the page is told so.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use crate::list::Goes;
use crate::wire::names::{PAGE_PASSES, Way};
use crate::wire::shape;
use crate::{Core, Zeroizing, arena, line, list, newer, pair, sheet, thread, words};

/// What of the page's is answered here.
pub const PAGE: &[&str] = &["page_ready", "page_open"];

/// What an Arena chat takes of what the computer takes too.
pub const ARENA_TOO: &[&str] = &[
    "phone_send",
    "phone_stop",
    "phone_follow",
    "queue_edit",
    "queue_cancel",
    "queue_clear",
    "queue_move",
    "queue_now",
    "queue_hold",
    "queue_continue",
    "state",
];

pub(crate) async fn heard(core: &Arc<Core>, bytes: &[u8]) {
    let Ok((what, m)) = shape::line(Way::PageToEngine, bytes) else {
        core.dropped.fetch_add(1, Ordering::Relaxed);
        // Words longer than a message holds are a person's all the same: that they did not go is said, with their key.
        // The note is made anew from the list as every line for the page is, so nothing of the line passes that is
        // not a number, a row or a key.
        if let Ok(m) = serde_json::from_slice::<Value>(bytes)
            && shape::too_long(Way::PageToEngine, &m)
        {
            core.note(&m, words::TOO_LONG);
        }
        return;
    };
    if what.name == "phone_thread" || what.name == "phone_follow" {
        draft(core, &m).await;
    }
    match what.name {
        "page_ready" => ready(core).await,
        "page_open" => open(core, &m).await,
        "phone_leave" => leave(core, &m).await,
        "page_computer" => {
            // The line goes to that computer; the list then shows its rows.
            if line::show(core, m["id"].as_str().unwrap_or("")).await {
                list::page(core, &m).await;
            } else {
                core.note(&m, words::line::NOT_THAT_ONE);
            }
        }
        n if list::PAGE.contains(&n) => list::page(core, &m).await,
        n if thread::PAGE.contains(&n) => thread::page(core, &m).await,
        n if arena::PAGE.contains(&n) => arena::page(core, &m).await,
        n if ARENA_TOO.contains(&n) && through_arena(core, &m) => {
            if n == "phone_follow" {
                // One at a time: a session the computer told of until now is not followed any more.
                line::leaves(core);
            }
            arena::page(core, &m).await;
        }
        // A chat that is in Arena alone, and Arena is not there: no word of it is the computer's.
        n if ARENA_TOO.contains(&n) && m["row"].as_str().is_some_and(|r| core.list.is_arenas(r)) => {
            if n == "phone_follow" {
                // The page shows this chat now, though nothing new of it comes: what it followed until now, here or
                // on the computer, it follows no more.
                arena::left(core);
                line::leaves(core);
            }
            core.note(&m, arena::why_not(core).await);
        }
        n => {
            debug_assert!(line::PAGE.contains(&n) || PAGE_PASSES.contains(&n), "{n}");
            if n == "phone_follow" {
                arena::left(core);
            }
            line::page(core, &m).await;
        }
    }
}

fn through_arena(core: &Core, m: &Value) -> bool {
    m["row"].as_str().is_some_and(|r| matches!(core.list.goes(r), Some(Goes::Arena { .. })))
}

/// Nothing is followed any more (`phone_leave`, which names no row): a chat of Arena's is let go here, and the
/// computer is told when there is a line to it. Only with neither is there something to say.
async fn leave(core: &Arc<Core>, m: &Value) {
    let chat = arena::left(core);
    match chat {
        Some(chat) if !core.line.up() => {
            core.calls.page(&json!({"type": "phone_leave", "n": m["n"], "row": core.list.row_of(&chat)}));
        }
        _ => line::page(core, m).await,
    }
}

async fn ready(core: &Arc<Core>) {
    known(core).await;
    let removed = {
        let mut line = core.line.held();
        line.told.clear();
        // The page knows nothing yet: how things stand is said even if it is as it was.
        line.said = None;
        line.page = true;
        line.removed.take()
    };
    state(core);
    if let Some(removed) = removed {
        core.note(&Value::Null, &removed);
    }
    list::page(core, &json!({"type": "phone_list"})).await;
}

/// Who this phone is paired with and signed in as is read, if it was not yet: before that nobody can say how things
/// stand.
pub(crate) async fn known(core: &Arc<Core>) {
    pair::known(core);
    arena::signin::account(core).await;
}

/// How things stand, told to the page when it is not what it was told last. The line to the computer may have something to
/// say before the sign-in was read: the page would hear that nobody is signed in. It is told once that is known
/// ([`known`]), which everything that tells a page for the first time waits for.
pub(crate) fn state(core: &Core) {
    if !arena::is_read(core) {
        return;
    }
    // Arena's own lock is let go before the line's is taken.
    let (arena, stands) = arena::standing(core);
    // One look at all of it, held until it is told: of two who tell it at once none tells the older one last.
    let mut line = core.line.held();
    let mut m = json!({
        "type": "app_state", "arena": arena, "can": [], "rights": [], "version": core.setup.app, "newer": line.newer,
    });
    line.tells(&mut m, stands, core.clock.now());
    if line.said.as_ref() != Some(&m) {
        core.calls.page(&m);
        line.said = Some(m);
    }
    // The open question's sheet stands with the line: away, back, a right taken, another computer shown.
    sheet::stands(core, &mut line);
}

/// What stood in a row's box when the page was here last: told when the page first asks for the row, before the answer.
async fn draft(core: &Core, m: &Value) {
    let row = m["row"].as_str().unwrap_or("");
    if !core.line.held().told.insert(row.to_string()) {
        return;
    }
    let draft = core.keep.draft(row).await.ok().flatten();
    // Words that were on their way to the computer when the app ended, and of which it said nothing: they are
    // the draft from now on, back in the box. They never go off by themselves. Those that are on the
    // line just now are left: the computer may still say that it has them.
    let mut left = core.keep.sending(row).await.unwrap_or_default();
    left.retain(|(key, _)| !core.line.on_its_way(key));
    let text = if left.is_empty() {
        draft
    } else {
        // After what the person wrote since, so that nothing of either is lost.
        let all = draft.iter().map(String::as_str).chain(left.iter().map(|(_, text)| text.as_str()));
        let text = all.collect::<Vec<_>>().join("\n\n");
        let _ = core.keep.set_draft(row, &text).await;
        Some(text)
    };
    for (key, _) in &left {
        let _ = core.keep.drop_sending(key).await;
    }
    if let Some(text) = text {
        core.calls.page(&json!({"type": "app_draft", "row": row, "text": text}));
    }
}

/// What the shell's settings and About show.
pub(crate) async fn settings(core: &Arc<Core>) {
    pair::known(core);
    let on = async |name| !matches!(core.keep.fact(name).await, Ok(Some(v)) if v == "off");
    let (newer, keep) = (on(newer::SWITCH).await, on("keep").await);
    let fault = std::fs::read_to_string(core.folder.last_fault()).ok();
    let computers: Vec<Value> = {
        let line = core.line.held();
        let all = line.paired.as_ref().map(|p| p.computers.as_slice()).unwrap_or_default();
        all.iter().map(|c| json!({"id": c.id, "name": words::line::named(&c.name), "seen": c.seen})).collect()
    };
    let arena = arena::signin::settings(core).await;
    core.calls.shell(&json!({
        "type": "show_settings", "version": core.setup.app, "newer": newer, "keep": keep, "computers": computers,
        "arena": arena, "fault": fault.as_deref().map(str::trim),
    }));
}

/// Opens a screen or a sheet of the shell's own, and does nothing else.
async fn open(core: &Arc<Core>, m: &Value) {
    if m["what"] == "ask" {
        return sheet::open(core, m).await;
    }
    if m["what"] == "settings" || m["what"] == "about" {
        settings(core).await;
    }
    core.calls.shell(&json!({"type": "show_screen", "what": m["what"]}));
    if m["what"] == "arena" {
        // What the paired computer knows of its Arena, for the form: asked beside the lines that come, as it may
        // take its time.
        let own = core.clone();
        core.run(async move { arena::signin::form(&own).await });
    }
    if m["what"] == "settings" {
        let own = core.clone();
        core.run(async move {
            if arena::connect::asked(&own).await {
                settings(&own).await;
            }
        });
    }
}

pub(crate) async fn shell(core: &Arc<Core>, bytes: &[u8], secret: Option<Zeroizing<Vec<u8>>>) {
    let Ok((what, m)) = shape::line(Way::ShellToEngine, bytes) else {
        core.dropped.fetch_add(1, Ordering::Relaxed);
        return;
    };
    match what.name {
        "shell_keys" => pair::keys(core, &m).await,
        "shell_code" => pair::code(core, &m).await,
        "shell_sheet" => {
            sheet::pressed(core, m["sheet"].as_u64().unwrap_or(0), m["press"].as_str().unwrap_or("")).await;
        }
        "shell_pairing_end" => pair::end(core),
        "shell_signin" | "shell_signin_code" | "shell_key" | "shell_ca" => arena::signin::shell(core, &m, secret).await,
        "shell_signin_end" => arena::signin::end(core),
        // Beside the lines that come, as in `open`.
        "shell_signin_form" => {
            let own = core.clone();
            core.run(async move { arena::signin::form(&own).await });
        }
        "shell_place" | "shell_cert" | "shell_cert_use" | "shell_cert_none" | "shell_connection" => {
            arena::connect::shell(core, &m, secret).await;
        }
        "shell_front" => {
            line::shell(core, &m).await;
            arena::shell(core, &m).await;
            if m["front"] == true {
                newer::front(core).await;
            }
        }
        "shell_locked" => {
            sheet::lock(core, m["locked"] == true);
            arena::shell(core, &m).await;
        }
        "shell_network" => {
            line::shell(core, &m).await;
            arena::shell(core, &m).await;
        }
        "shell_watch_ended" => line::shell(core, &m).await,
        "shell_link" => link(core, m["url"].as_str().unwrap_or("")),
        "shell_shared" => core.calls.page(&json!({"type": "app_words", "text": m["text"]})),
        "shell_setting" => {
            let name = if m["name"] == "keep" { "keep" } else { newer::SWITCH };
            let on = if m["on"] == true { "on" } else { "off" };
            if core.keep.set_fact(name, on).await.is_err() {
                core.note(&m, words::NOT_KEPT);
            }
            if name == newer::SWITCH {
                newer::switched(core, m["on"] == true).await;
            }
            settings(core).await;
        }
        "shell_forget" => {
            let id = m["id"].as_str();
            let done = |what: &str| json!({"type": "show_forgotten", "what": what});
            match m["what"].as_str() {
                Some("computer") => {
                    pair::forget(core, id).await;
                    arena::connect::left(core);
                    core.calls.shell(&done("computer"));
                }
                what => {
                    let all = what != Some("arena");
                    if all {
                        pair::forget(core, None).await;
                        arena::connect::left(core);
                    }
                    let revoked = arena::signin::forget(core).await;
                    if all {
                        list::forget(core, None).await;
                    }
                    // Beside the lines that come: Arena is waited for, and may not answer.
                    let own = core.clone();
                    core.run(async move {
                        revoked.await;
                        own.calls.shell(&done(if all { "everything" } else { "arena" }));
                    });
                }
            }
        }
        _ => {}
    }
}

/// `codearena://waiting`, `codearena://history`, `codearena://new`, `codearena://row/ID`: a link opens a screen and
/// does nothing else. Any other opens Work.
fn link(core: &Core, url: &str) {
    let rest = url.strip_prefix("codearena://").unwrap_or("").trim_end_matches('/');
    let to = match rest {
        "history" => json!({"type": "app_go", "to": "history"}),
        "new" => json!({"type": "app_go", "to": "new"}),
        _ => match rest.strip_prefix("row/") {
            Some(row) if !row.is_empty() => json!({"type": "app_go", "to": "row", "row": row}),
            _ => json!({"type": "app_go", "to": "work"}),
        },
    };
    core.calls.page(&to);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::names;

    #[test]
    fn every_word_of_the_page_is_answered_by_one_part() {
        let mut answered: Vec<&str> = [PAGE, list::PAGE, thread::PAGE, arena::PAGE, line::PAGE, PAGE_PASSES]
            .into_iter()
            .flatten()
            .copied()
            .collect();
        answered.sort_unstable();
        let mut said: Vec<&str> = names::all(Way::PageToEngine).collect();
        said.sort_unstable();
        assert_eq!(answered, said);
        assert!(ARENA_TOO.iter().all(|n| PAGE_PASSES.contains(n)));
    }
}
