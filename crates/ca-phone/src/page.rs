//! What comes in, taken apart: the page's lines by the page's list, the shell's by the shell's, each given to its part.
//! A line that is not on its list is dropped and counted: the page has no word for a yes, for pairing, for a password or
//! for forgetting.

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
        return;
    };
    match what.name {
        "page_ready" => ready(core),
        "page_open" => open(core, &m).await,
        n if list::PAGE.contains(&n) => list::page(core, &m).await,
        n if thread::PAGE.contains(&n) => thread::page(core, &m).await,
        n if arena::PAGE.contains(&n) => arena::page(core, &m).await,
        n if ARENA_TOO.contains(&n) && through_arena(core, &m) => arena::page(core, &m).await,
        n => {
            debug_assert!(line::PAGE.contains(&n) || PAGE_PASSES.contains(&n), "{n}");
            line::page(core, &m).await;
        }
    }
}

fn through_arena(core: &Core, m: &Value) -> bool {
    m["row"].as_str().is_some_and(|r| matches!(core.list.goes(r), Some(Goes::Arena { .. })))
}

fn ready(core: &Core) {
    core.calls.page(&json!({
        "type": "app_state", "computer": {"known": false}, "arena": {"known": false}, "can": [], "rights": [],
        "version": core.setup.app,
    }));
}

/// Opens a screen or a sheet of the shell's own, and does nothing else.
async fn open(core: &Arc<Core>, m: &Value) {
    if m["what"] == "ask" {
        return sheet::open(core, m).await;
    }
    core.calls.shell(&json!({"type": "show_screen", "what": m["what"]}));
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
        "shell_signin" | "shell_signin_code" | "shell_key" | "shell_ca" => arena::signin::shell(core, &m, secret).await,
        "shell_front" => {
            line::shell(core, &m).await;
            arena::shell(core, &m).await;
            if m["front"] == true {
                newer::front(core).await;
            }
        }
        "shell_locked" => arena::shell(core, &m).await,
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
        }
        "shell_forget" => {
            let id = m["id"].as_str();
            match m["what"].as_str() {
                Some("computer") => pair::forget(core, id).await,
                Some("arena") => arena::signin::forget(core).await,
                _ => {
                    pair::forget(core, None).await;
                    arena::signin::forget(core).await;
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
