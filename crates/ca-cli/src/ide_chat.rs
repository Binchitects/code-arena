//! The chat's own messages in the IDE: the box's history, the folders and the library a mention or a `/`
//! offers, a message's context, quote and rating, the preview of going back, and the built-in commands.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! Each of the chat's parts is a file of its own under `ide_chat/`, and this file only hands each call on: a part
//! adds its messages to `MESSAGES`, an arm to the function that answers them, and a line to `shape` when it has a
//! share in a message sent. So two parts written at once touch one line each here.
//!
//! - `history.rs`: what was sent in this folder, for the box's ↑ (`history`), and each line sent kept in it.
//! - `library.rs`: the commands and skills the box's `/` offers (`library`), and a line of several `/names` sent.
//! - `replay.rs`: the running turn kept for a face that comes in late (the driver's turn loop keeps it).
//! - `mentions.rs`: any folder listed for a whole path typed after @ (`folders`), and what a message's mentions
//!   sent with it named for its chips (`attached`).
//! - `pickers.rs`: what the pickers offer, in `state` (the models as the gateway describes them, the levels of
//!   thinking, the modes).
//! - `queue.rs`: the messages sent while a turn runs, numbered, changed or taken back until read (`queue_edit`,
//!   `queue_cancel`, `queue_clear`), and said to be read (`took_in`); and the queue, whose messages run once the work is
//!   over (`send{when: "after"}`, `queue_move`, `queue_now`, `queue_hold`, `queue_continue`).
//! - `compaction.rs`: where the chat was compacted (`compacting`, `compacted`, and the mark and `covered` in each
//!   page of the thread).
//! - `context.rs`: what fills the window, piece by piece (`context_detail`'s parts), when it compacts and who set
//!   it (`compact` in `state` and `status`), and that changed from the window (`compact_at`).
//! - `pieces.rs`: the lines of files a message is sent with (its `context`), read for the model and named in its
//!   `files`.
//! - `quotes.rs`: a message that quotes part of an answer (`send{quote}`): the quote put first for the model.
//! - `rating.rs`: an answer's thumbs, kept with it and told to Arena by the sync (`rate`), in every session.
//! - `times.rs`: how a turn's time went: the model's, the calls' and the person's, said with its end.
//! - `rewind.rs`: what going back to a question would do (`rewind_preview`), and a question asked again.
//! - `builtins.rs`: the chat's own commands (`/help`, `/model`, ... and `!command`) answered in the thread or by
//!   opening a view (`ui_action`), and what follows each turn (`git.autoCommit`, the status line, the notices).

use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Sent, Shared, TurnEnd, kind};
use crate::session::Prepared;

pub(crate) mod builtins;
pub mod compaction;
pub mod context;
mod history;
pub(crate) mod library;
pub mod mentions;
pub mod pickers;
pub(crate) mod pieces;
pub mod queue;
pub mod quotes;
pub(crate) mod rating;
pub mod replay;
pub mod rewind;
pub(crate) mod times;

/// This area in the driver.
pub struct Here;

/// Which way a plain Send goes while the agent works (`chat.whileWorking`): `steer`, into the run, or `queue`. The
/// faces read it in `state` and `status`, and say with each message which way it goes (`send{when}`).
fn while_working(sh: &Shared) -> String {
    crate::ide_settings::current(sh).string(&ca_settings::schema::WHILE_WORKING).unwrap_or_else(|| "steer".into())
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("history", Rule::Turn),
        ("library", Rule::Turn),
        ("folders", Rule::Turn),
        ("queue_edit", Rule::Turn),
        ("queue_cancel", Rule::Turn),
        ("queue_clear", Rule::Turn),
        ("queue_move", Rule::Turn),
        ("queue_now", Rule::Turn),
        ("queue_hold", Rule::Turn),
        ("queue_continue", Rule::Turn),
        ("rewind_preview", Rule::Turn),
        ("compact_at", Rule::Queue),
        ("rate", Rule::Turn),
        // A `!command` run as root ended (it ran apart, so that sudo's password could be asked meanwhile).
        ("_own_line", Rule::Queue),
    ];

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "history" => history::asked(sh, m),
            "library" => library::asked(sh, m),
            "folders" => mentions::asked(sh, m),
            name if name.starts_with("queue_") => queue::asked(sh, m),
            "rewind_preview" => rewind::asked(sh, m),
            "rate" => rating::asked(sh, m),
            _ => false,
        }
    }

    fn state(sh: &Shared, p: Option<&Prepared>, v: &mut Value) {
        pickers::state(sh, v);
        v["queued"] = queue::items(sh);
        v["queue"] = queue::stands(sh);
        v["while_working"] = json!(while_working(sh));
        context::compact(sh, p, v);
        rating::state(sh, v);
        builtins::state(sh, v);
    }

    fn status(sh: &Shared, p: Option<&Prepared>, v: &mut Value) {
        context::compact(sh, p, v);
        v["while_working"] = json!(while_working(sh));
    }

    fn start(sh: &Shared) {
        context::start(sh);
        builtins::start(sh);
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        match kind(m) {
            "compact_at" => context::set(ctx, m),
            "_own_line" => builtins::own_line_ended(ctx, m),
            _ => return false,
        }
        true
    }

    fn shape(sh: &Shared, sent: &mut Sent) {
        pieces::sent(sh, sent);
        history::sent(sh, sent);
        quotes::sent(sh, sent);
        builtins::shape(sent);
    }

    async fn command(ctx: &mut Ctx<'_>, sent: &mut Sent) {
        builtins::command(ctx, sent).await;
    }

    async fn before_turn(ctx: &mut Ctx<'_>, message: &str) {
        mentions::before_turn(ctx, message).await;
        builtins::before_turn(ctx).await;
    }

    async fn after_turn(ctx: &mut Ctx<'_>, end: &TurnEnd) {
        builtins::after_turn(ctx, end).await;
    }
}
