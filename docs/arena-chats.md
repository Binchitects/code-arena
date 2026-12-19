# Chats kept with Arena: reading the web's side

When a session is kept with a chat in Arena (`arena.syncChats` on, signed in), Code Arena takes in what the web chat
gained before each turn and when the Sessions view continues one of Arena's chats. This page says what it does when
the web's side cannot be read whole, and what the person is told. It changes no format.

## What is said, and when

- **Messages that could not be shown.** One that has no id, no readable role or no readable shape is left out, and the
  rest comes in. Said once for the session: "N messages of this web chat could not be shown here: the rest are."
- **A page that could not be kept at all.** Arena gives a long chat in pages of 200. If every message of a page that
  has more after it is unreadable or cannot be stored, the pages after it are not asked for (they would be asked for
  for ever). Said once for the session, with the count of that page: "200 messages of this web chat could not be kept
  here, and the messages after them were left out." A page the session already has is not that case and is not said.
- **An answer that is no chat.** Said in plain words ("Arena answered with something Code Arena could not read as a
  chat ..."), with nothing of the parser in it. The parser's own words are kept in the result's `detail`, for a log.
- **The first read of a run** goes without the chat's stamp, so that a session an older version left short goes on.
  That is spent only when a read comes back with messages: a first request that failed (Arena out of reach) leaves the
  next one still the first.

## What the model reads

The stored session keeps every message it was given. The model's view of it (`Store::model_view`) is repaired so that a
provider does not refuse it when a message was left out above:

- a tool result whose call is not before it (its message was the one left out) is not sent to the model;
- a call in the middle of the conversation that no result answers gets one that says "This result was not kept";
- calls at the very end are left alone: the turn gives them their own result when it begins, as it always did.

## Paging the list of Arena's chats

Arena's `before` is strict: it gives the chats updated before the date. The Sessions view asks for the list in pages
of at most 200 and asks the next page "before" the oldest date of the page that is newer than the page's last chat, not
"before" the last chat's own date; chats that share the last date and did not fit on the page are then not lost (the
chats of that date that were given are given again and dropped). When a whole page has one date, there is no such date
and the page's own is used: the chats of that date past the page cannot be asked for, and the list ends there.

## Not verified

None of this was run against a live Arena. It is tested against mock servers written from the shapes Arena's source
gives (`crates/ca-sync/src/old_shapes.rs`, `crates/ca-arena/tests/old_shapes.rs`).
