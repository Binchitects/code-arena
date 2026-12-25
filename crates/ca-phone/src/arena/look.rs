//! While the app is in front: Arena's stream of what changed in the person's chats, and the list asked for anew after
//! each change. Nothing of it runs behind, locked, or signed out.

use std::sync::Arc;

use ca_arena::ArenaError;

use super::chats::ChatError;
use super::{Seen, chats, clients};
use crate::{Core, No};

/// Looks after the list from now on, unless somebody does.
pub(super) fn after(core: &Arc<Core>) {
    if !wanted(core) || std::mem::replace(&mut core.arena.state().looking, true) {
        return;
    }
    let own = core.clone();
    core.run(async move {
        while wanted(&own) {
            once(&own).await;
        }
        own.arena.state().looking = false;
        // Wanted again since it was looked at last, by one who saw that somebody looks.
        if wanted(&own) {
            after(&own);
        }
    });
}

fn wanted(core: &Core) -> bool {
    let state = core.arena.state();
    !state.behind && !state.locked && !matches!(state.account, Seen::Nobody)
}

/// The list, then every change until the stream ends or the app turns away.
async fn once(core: &Arc<Core>) {
    let turned = core.arena.turned.notified();
    let times = core.arena.times;
    let looked = async {
        let stream = match chats::look(core).await {
            // A key that is refused is refused again: nothing is asked before something changes here.
            Err(ChatError::Arena(ArenaError::Key(_) | ArenaError::Refused(_)) | ChatError::Keystore(No::Gone)) => {
                return std::future::pending().await;
            }
            Err(_) => None,
            Ok(()) => match clients(core).await {
                Ok(c) => c.arena.watch().await.ok(),
                Err(_) => None,
            },
        };
        let Some(mut stream) = stream else {
            // No stream here, or Arena is away: asked again after a while.
            return tokio::time::sleep(times.look).await;
        };
        loop {
            // The first thing it says is that it watches: what changed between the list and that is asked for too.
            let said = tokio::time::timeout(times.look, stream.next()).await;
            match said {
                Ok(None) => return,
                // It says nothing of another program's turn that begins or ends: with a chat on the screen the list is
                // asked for now and then.
                Ok(Some(None)) | Err(_) => {
                    if core.arena.state().followed.is_some() && chats::look(core).await.is_err() {
                        return;
                    }
                }
                Ok(Some(Some(change))) => {
                    let mut changed: Vec<String> = change.id.into_iter().collect();
                    let until = tokio::time::Instant::now() + times.together;
                    while let Ok(Some(more)) = tokio::time::timeout_at(until, stream.next()).await {
                        changed.extend(more.and_then(|c| c.id));
                    }
                    if chats::look(core).await.is_err() {
                        return;
                    }
                    let followed = core.arena.state().followed.clone();
                    if let Some(chat) = followed.filter(|f| changed.contains(f)) {
                        chats::moved(core, &chat).await;
                    }
                }
            }
        }
    };
    tokio::select! {
        () = looked => {}
        () = turned => {}
    }
}
