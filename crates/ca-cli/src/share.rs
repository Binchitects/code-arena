//! `/share`: a session kept with a chat in Arena is sent there whole and its page opened, where the Share button is; for
//! any other it points to `/export`.
//!
//! What was said may hold secrets (a key a command printed), so the first `/share` only says what it would do and warns;
//! `/share yes` after it does it. Nothing waits for an answer: where nobody is there to give one, nothing is sent and
//! no page is opened.

use std::sync::Mutex;
use std::time::Duration;

use ca_sync::{ChatSync, Share};

/// How long what Arena lacks may take to reach it.
const LIMIT: Duration = Duration::from_secs(10);

/// The session the person was last warned of: a yes to no question is not one.
static WARNED: Mutex<Option<String>> = Mutex::new(None);

const ELSE: &str = "/export writes it to a file to share (it may hold secrets: look through it first).";

/// The command, and what is said of it. `open` opens a page in the person's browser: whether it did.
pub async fn command(words: &str, sync: Option<&ChatSync>, open: impl FnOnce(&str) -> bool) -> String {
    let Some(sync) = sync.filter(|s| !s.kept_here()) else {
        return format!("This session is kept here only, with no chat in Arena to share. {ELSE}");
    };
    let warned = || WARNED.lock().unwrap_or_else(|e| e.into_inner());
    match words.trim().to_lowercase().as_str() {
        "yes" if warned().take().as_deref() == Some(sync.session()) => {}
        "" | "yes" => {
            *warned() = Some(sync.session().to_string());
            return "This session's chat in Arena holds all that was said and what the tools gave: files that were read, \
                    what commands printed. Any of it may be a secret, and whoever you share the chat with reads it. \
                    Look through it first.\n/share yes sends Arena what it lacks and opens the chat's page, where the \
                    Share button is; nothing is shared before you press it."
                .into();
        }
        "no" => {
            *warned() = None;
            return "Not shared.".into();
        }
        _ => return "Say /share, then /share yes.".into(),
    }
    match sync.share(LIMIT).await {
        Share::KeptHere => format!("This session is kept here only, with no chat in Arena to share. {ELSE}"),
        Share::NoChat(why) => format!("There is no chat in Arena to share yet: {}. {ELSE}", why.trim_end_matches('.')),
        Share::At { address, lacking, why } => {
            let opened = if open(&address) { "opened in your browser" } else { "open it in your browser" };
            let mut said = format!("{address}\nThe chat's page ({opened}): its Share button shares it.");
            if lacking > 0 {
                let why = why.unwrap_or_default();
                said.push_str(&format!(
                    "\n{lacking} message(s) are not in it yet: {}. They are sent again by themselves.",
                    why.trim_end_matches('.')
                ));
            }
            said
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ca_arena::ArenaClient;
    use ca_llm::Message;
    use ca_session::Store;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn kept(server: &MockServer) -> Arc<ChatSync> {
        let ok = |v| ResponseTemplate::new(200).set_body_json(v);
        Mock::given(method("POST"))
            .and(path("/api/code-arena/chats"))
            .respond_with(ok(json!({"id": "chat-1", "created": true})))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/chats/chat-1/messages"))
            .respond_with(ok(json!({"ids": ["a1"], "count": 1, "stamp": "s", "summarized": false})))
            .mount(server)
            .await;
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "qwen", "ask").expect("create");
        store.append(&id, &Message::user("read the parser"), true).expect("said");
        let arena = ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("client");
        let store = Arc::new(Mutex::new(store));
        let sync = ChatSync::new(arena, store, id, "/w".into(), None, "qwen".into(), Arc::new(|_, _| {}));
        sync.start();
        sync
    }

    #[tokio::test]
    async fn it_warns_first_and_only_the_yes_after_that_sends_and_opens() {
        let opened = AtomicUsize::new(0);
        let open = |_: &str| {
            opened.fetch_add(1, Ordering::SeqCst);
            true
        };
        let said = command("yes", None, open).await;
        assert!(said.contains("kept here only") && said.contains("/export"), "{said}");

        let server = MockServer::start().await;
        let sync = kept(&server).await;
        // A yes that comes before the warning is given the warning.
        for words in ["yes", "", "what?", "no", "yes"] {
            let said = command(words, Some(&sync), open).await;
            assert!(!said.contains("/chat/"), "{words}: {said}");
            assert_eq!(said.contains("may be a secret"), matches!(words, "" | "yes"), "{words}: {said}");
        }
        assert_eq!(opened.load(Ordering::SeqCst), 0, "nothing was opened before the yes");
        let said = command("yes", Some(&sync), open).await;
        assert!(said.starts_with(&format!("{}/chat/chat-1\n", server.uri())), "{said}");
        assert!(said.contains("opened in your browser") && said.contains("Share button"), "{said}");
        assert!(!said.contains("not in it yet"), "{said}");
        assert_eq!(opened.load(Ordering::SeqCst), 1);

        sync.set_on(false);
        let said = command("", Some(&sync), open).await;
        assert!(said.contains("/export") && opened.load(Ordering::SeqCst) == 1, "{said}");
    }
}
