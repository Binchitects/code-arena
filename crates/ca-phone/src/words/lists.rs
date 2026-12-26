//! What is said of the list, of a thread and of the kept copy.

pub const COMPUTER_AWAY: &str = "The computer is away.";
pub const ARENA_AWAY: &str = "Arena is away.";
pub const BOTH_AWAY: &str = "The computer and Arena are away.";
pub const ON_THE_COMPUTER: &str = "This chat is on the computer only, and the computer is away.";

/// Of a search with the computer away.
pub const ONLY_KEPT: &str = "Only what is kept on this phone could be searched.";

pub const NOT_KEPT_HERE: &str = "This chat is not kept on this phone.";
/// Of a thread that goes on further back than what is kept.
pub const EARLIER_NOT_KEPT: &str = "What comes before this is not kept on this phone.";
/// The computer answers, and has no such session any more.
pub const GONE: &str = "This chat is not on the computer any more.";
pub const COMPUTER_DID_NOT: &str = "The computer did not give this chat, and it is not kept on this phone.";
pub const ARENA_DID_NOT: &str = "Arena did not give this chat, and it is not kept on this phone.";
/// Stands in the thread, in its place.
pub const NEWER_IN_ARENA: &str = "More was written in this chat through Arena. The computer does not have it yet.";
pub const NOT_FORGOTTEN: &str = "Not everything could be taken off this phone. Try again.";

/// Somebody else's program answers in the chat now.
pub fn works_there(name: &str) -> String {
    if name.trim().is_empty() {
        "Another program works in this chat.".into()
    } else {
        format!("{name} works in this chat.")
    }
}
