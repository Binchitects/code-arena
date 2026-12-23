//! What `/share` needs of a session's chat in Arena: what Arena lacks sent, and the page the chat is at. Arena shares a
//! chat from that page (its Share button); nothing is made public from here.

use std::time::Duration;

use super::ChatSync;

/// How a session stands for sharing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Share {
    /// It is not kept in Arena: the person turned that off for it, or this Arena keeps no chats.
    KeptHere,
    /// There is no chat of it yet, and why.
    NoChat(String),
    /// The chat's page. `lacking` messages did not reach Arena, for the reason `why`.
    At { address: String, lacking: usize, why: Option<String> },
}

impl ChatSync {
    /// The page of a chat.
    pub(crate) fn address_of(&self, chat: &str) -> String {
        format!("{}/chat/{chat}", self.arena.base())
    }

    /// The page of the session's chat, once Arena has one.
    pub fn address(&self) -> Option<String> {
        self.chat_id().map(|c| self.address_of(&c))
    }

    /// Sends what Arena lacks, waiting `limit` at most, and says where the chat is.
    pub async fn share(&self, limit: Duration) -> Share {
        if self.kept_here() {
            return Share::KeptHere;
        }
        // While a project is still to be chosen nothing is sent: waiting would not change that.
        if self.address().is_none()
            && let Some(why) = self.held_now()
        {
            return Share::NoChat(why);
        }
        if self.pending() == 0 && self.address().is_none() {
            return Share::NoChat("nothing has been said in this session yet".into());
        }
        self.flush(limit).await;
        // What Arena said meanwhile: it may be one that keeps no chats.
        if self.kept_here() {
            return Share::KeptHere;
        }
        let lacking = self.pending();
        let why = || {
            if self.behind() {
                return "the web chat has messages this session takes in at its next turn".to_string();
            }
            self.trouble().unwrap_or_else(|| "Arena did not take them in time".into())
        };
        match self.address() {
            Some(address) => Share::At { address, lacking, why: (lacking > 0).then(why) },
            None => Share::NoChat(why()),
        }
    }
}
