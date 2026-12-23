//! Messages an outage left unsent, sent without their session being opened again.
//!
//! A session kept in step with a chat in Arena leaves a note in `chat-backlog/` of the data folder, named by the
//! session and holding the Arena's address. Each later start with chat sync on goes over the notes of that Arena in
//! the background: a session open somewhere is left to who has it, one Arena has in full (or that is kept here only)
//! loses its note, and the rest is sent. While Arena is out of reach the pass is made again, less and less often, as
//! long as the process lives. A session with no note (kept before notes were, or never synced) is not sent.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_session::Store;

/// The longest wait between two passes.
const AT_MOST: Duration = Duration::from_secs(600);

fn folder(data: &Path) -> PathBuf {
    data.join("chat-backlog")
}

/// `session` is kept with a chat of the Arena at `base`.
pub fn note(data: &Path, base: &str, session: &str) {
    // Whole or not at all: a part of the address would match no Arena, and the session would never be sent.
    let _ = ca_core::durable::write_private(&folder(data).join(session), base.as_bytes());
}

/// The sessions noted for the Arena at `base`.
fn noted(data: &Path, base: &str) -> Vec<String> {
    let Ok(all) = std::fs::read_dir(folder(data)) else { return vec![] };
    all.filter_map(Result::ok)
        // What a write cut off by a power cut left beside a note is no note.
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|b| b == base))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

/// At a session's start, once its sync and project are set.
pub fn start(p: &crate::session::Prepared, app: &crate::app::App) {
    let (Some(sync), Ok(rt)) = (&p.sync, tokio::runtime::Handle::try_current()) else { return };
    let arena = sync.arena().clone();
    let data = app.paths.data.clone();
    note(&data, arena.base(), &p.session);
    let caps = ca_arena::Kept::file(&app.paths.servers_dir(), arena.base());
    // Where a session needs a project before its chat is made, one with neither is left to its own next start.
    let needs_project = crate::projects::needed(app);
    let project: Project = {
        let data = data.clone();
        let set = app.settings.string(&ca_settings::schema::ARENA_PROJECT).map(|s| s.trim().to_string());
        Box::new(move |session, place| {
            if !needs_project {
                return Some(None);
            }
            let own = crate::projects::remembered(&data, session, place).map(|c| c.id);
            own.or_else(|| set.clone().filter(|s| !s.is_empty())).map(Some)
        })
    };
    let store = p.store.clone();
    let current = p.session.clone();
    rt.spawn(async move {
        let mut wait = Duration::from_secs(30);
        loop {
            let supported = match arena.capabilities_kept(&caps).await {
                Ok(c) if !c.has(ca_arena::Feature::ChatSync) => return,
                Ok(_) => true,
                Err(_) => false,
            };
            if supported && !pass(&data, &arena, &store, &current, &project).await {
                return;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(AT_MOST);
        }
    });
}

/// The project a session's new chat goes into: `Some(None)` none, `None` one is needed and there is none yet.
type Project = Box<dyn Fn(&str, &str) -> Option<Option<String>> + Send + Sync>;

/// One pass over the notes; whether something is left that may go later.
async fn pass(
    data: &Path,
    arena: &ca_arena::ArenaClient,
    store: &Arc<Mutex<Store>>,
    current: &str,
    project: &Project,
) -> bool {
    let mut left = false;
    for session in noted(data, arena.base()) {
        if session == current {
            continue;
        }
        let looked = {
            let Ok(s) = store.lock() else { return false };
            if crate::session::held_here(&session) || crate::session::cut_off::held_elsewhere(&s, &session) {
                continue;
            }
            s.summary(&session).ok().zip(s.chat_link(&session).ok())
        };
        let forget = || {
            let _ = std::fs::remove_file(folder(data).join(&session));
        };
        let Some((summary, link)) = looked else {
            forget();
            continue;
        };
        let quiet: ca_sync::Notice = Arc::new(|_, _| {});
        let sync = ca_sync::ChatSync::new(
            arena.clone(),
            store.clone(),
            session.clone(),
            summary.folder.clone(),
            Some(ca_memory::keys::project_key(Path::new(&summary.folder))),
            summary.model.clone(),
            quiet,
        );
        if sync.pending() == 0 {
            forget();
            continue;
        }
        if link.chat.is_none() {
            match project(&session, &summary.folder) {
                Some(p) => sync.put_in_on_make(p),
                None => continue,
            }
        }
        let pushed = sync.push().await;
        if sync.pending() == 0 {
            forget();
        } else if matches!(pushed, ca_sync::Pushed::Retry(_)) {
            left = true;
            if sync.trouble().is_some() {
                // Arena does not take it now: the others are not tried against it either.
                return true;
            }
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn a_session_left_unsent_is_sent_by_a_later_one_and_its_note_goes() {
        let dir = tempfile::tempdir().expect("temp");
        let data = dir.path();
        let store = Store::open(&data.join("sessions.db")).expect("store");
        let old = store.create("/work/shop", "m", "ask").expect("old");
        store.append(&old, &Message::user("hello"), true).expect("kept");
        let never = store.create("/work/shop", "m", "ask").expect("never synced");
        store.append(&never, &Message::user("private"), true).expect("kept");
        let store = Arc::new(Mutex::new(store));
        let server = MockServer::start().await;
        let arena =
            ca_arena::ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("arena");
        note(data, arena.base(), &old);
        let project: Project = Box::new(|_, _| Some(None));
        // Out of reach (a server error): kept for later.
        assert!(pass(data, &arena, &store, "now", &project).await);
        assert_eq!(noted(data, arena.base()), std::slice::from_ref(&old));
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/chats"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "c1", "stamp": "s0"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/chats/c1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ids": ["a1"], "stamp": "s1"})))
            .mount(&server)
            .await;
        assert!(!pass(data, &arena, &store, "now", &project).await);
        assert!(noted(data, arena.base()).is_empty());
        let s = store.lock().expect("store");
        assert!(s.unsent(&old, 10).expect("unsent").is_empty());
        assert_eq!(s.unsent(&never, 10).expect("unsent").len(), 1, "a session with no note is not sent");
    }
}
