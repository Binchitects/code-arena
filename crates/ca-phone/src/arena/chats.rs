//! Arena's chats: the list, a chat read on from its stamp, what is added to one, and who holds it. Lane H's. Nothing is
//! read yet.

use std::sync::Arc;

use crate::Core;
use crate::thread::Page;

/// Why Arena did not give it. `words::arena` makes the sentence of it.
#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("not signed in")]
    NotSignedIn,
    #[error(transparent)]
    Arena(#[from] ca_arena::ArenaError),
    #[error("not there yet")]
    NotYet,
}

/// A page of a chat, as `thread` tells it: the last turns, or those before `before`.
pub async fn thread(_core: &Arc<Core>, _chat: &str, _before: Option<&str>) -> Result<Page, ChatError> {
    Err(ChatError::NotSignedIn)
}

/// The list asked for anew; what comes goes to `list::arena`.
pub async fn look(_core: &Arc<Core>) -> Result<(), ChatError> {
    Err(ChatError::NotSignedIn)
}
