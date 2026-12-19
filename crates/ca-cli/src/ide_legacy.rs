//! The chats of the older .NET Code Arena, offered to the IDE's person and brought over when they say so
//! (`import_legacy.rs` does the work and keeps its rules: the old files are only read, once is once, nothing is sent
//! to Arena, never silent).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.
//!
//! - `state.legacy_chats{count, said}`: gained when old chats are on this computer, not yet brought over, and the
//!   person has not put the offer away (or the terminal said it already). It is looked for once, when the first
//!   `state` is made, so every face has it from the start, whenever it comes. `count` is how many, `said` the words
//!   for a banner ("Found 3 chats from the older Code Arena (.NET). Bring them over?"). The faces show it as a
//!   notice with two buttons, Bring over and Not now.
//! - `legacy_scan` [T] → `legacy_found{count, said}`: asked again at once (from the palette's "Bring over chats of
//!   the older Code Arena"); `count` is every chat not yet brought over, whether the offer was put away or not.
//! - `legacy_import{dry_run?}` [T] → `legacy_done{imported, messages, already, empty, skipped_messages, bad_lines,
//!   problems, said, dry_run}` (`said` is the plain-words report, never a chat's words). The sessions are then in the
//!   store: the faces read their lists again.
//! - `legacy_dismiss` [T] → `legacy_found{count: 0}`: Not now; the offer is not made again (the palette still brings
//!   them over). A face sends it only for an explicit "Not now": a notification closed without a click is no answer,
//!   and the offer comes again at the next start.

use std::sync::Mutex;

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::import_legacy::{Places, bring_over, locations, render, session_files, waiting_among};

/// This area in the driver.
pub struct Here;

/// How many old chats wait, as last looked (None: not looked yet).
#[derive(Default)]
struct Kept {
    count: Mutex<Option<usize>>,
}

fn places(sh: &Shared) -> Places {
    Places::from_env(&sh.paths.data, sh.home.as_deref())
}

fn said(n: usize) -> String {
    format!(
        "Found {} from the older Code Arena (.NET). Bring {} over? The old files are not changed and nothing is sent to Arena.",
        if n == 1 { "1 chat".to_string() } else { format!("{n} chats") },
        if n == 1 { "it" } else { "them" }
    )
}

/// Looks for old chats not yet brought over (the names of the files and the first 16 KB of each). The store is held
/// for the list of what was brought over, not while the files are looked at.
fn look(store: &Mutex<ca_session::Store>, p: &Places) -> usize {
    let known = store.lock().map(|s| s.imported_sources().unwrap_or_default()).unwrap_or_default();
    waiting_among(&known, &session_files(&locations(p)))
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("legacy_scan", Rule::Turn), ("legacy_import", Rule::Turn), ("legacy_dismiss", Rule::Turn)];

    fn state(sh: &Shared, _p: Option<&crate::session::Prepared>, v: &mut Value) {
        let p = places(sh);
        let kept = sh.kept.of::<Kept>();
        let Ok(mut count) = kept.count.lock() else { return };
        // Looked once, when the first `state` is made (the faces have it from the start, whenever they come): none
        // when the person put the offer away, or the terminal said it already.
        let n = *count.get_or_insert_with(|| {
            if p.data.join("legacy-asked").exists() {
                return 0;
            }
            look(&sh.store, &p)
        });
        if n > 0 {
            v["legacy_chats"] = json!({"count": n, "said": said(n)});
        }
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let k = kind(m).to_string();
        if !Self::MESSAGES.iter().any(|(name, _)| *name == k) {
            return false;
        }
        let (out, kept, p) = (sh.out.clone(), sh.kept.of::<Kept>(), places(sh));
        let dry = m["dry_run"] == true;
        tokio::task::spawn_blocking(move || match k.as_str() {
            "legacy_scan" => {
                let n =
                    ca_session::Store::open(&p.data.join("sessions.db")).map(|s| look(&Mutex::new(s), &p)).unwrap_or(0);
                send(&out, json!({"type": "legacy_found", "count": n, "said": said(n)}));
            }
            "legacy_dismiss" => {
                let _ = std::fs::create_dir_all(&p.data).and_then(|()| std::fs::write(p.data.join("legacy-asked"), ""));
                if let Ok(mut c) = kept.count.lock() {
                    *c = Some(0);
                }
                send(&out, json!({"type": "legacy_found", "count": 0}));
            }
            _ => {
                let looked = locations(&p);
                let files = session_files(&looked);
                // Its own connection: the session's store is not held for as long as the files take.
                let reply = match ca_session::Store::open(&p.data.join("sessions.db")) {
                    Ok(store) => {
                        let r = bring_over(&store, &files, dry);
                        if !dry {
                            let _ = std::fs::create_dir_all(&p.data)
                                .and_then(|()| std::fs::write(p.data.join("legacy-asked"), ""));
                            if let Ok(mut c) = kept.count.lock() {
                                *c = Some(0);
                            }
                        }
                        json!({"type": "legacy_done", "dry_run": dry, "imported": r.imported, "messages": r.messages,
                               "already": r.already, "empty": r.empty, "skipped_messages": r.skipped_messages,
                               "bad_lines": r.bad_lines, "too_long": r.too_long, "problems": r.problems, "said": render(&r, dry, &looked)})
                    }
                    Err(e) => json!({"type": "legacy_done", "dry_run": dry, "imported": 0, "messages": 0, "already": 0,
                                     "empty": 0, "skipped_messages": 0, "bad_lines": 0,
                                     "problems": [format!("the session store could not be opened ({e})")],
                                     "said": "The chats could not be brought over: the session store could not be opened."}),
                };
                send(&out, reply);
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offer_says_how_many_in_plain_words() {
        assert!(said(1).starts_with("Found 1 chat from the older Code Arena (.NET). Bring it over?"));
        assert!(said(3).starts_with("Found 3 chats"));
    }
}
