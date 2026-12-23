//! `/resolve [PATH]` in the driver: the conflicts of what is under way in git given to the agent (`crate::conflicts`
//! does it). It has no message of its own: a face's button sends the line as the person would type it.

use std::sync::Arc;

use crate::conflicts::{Begun, Desk};
use crate::ide_ext::{Area, Ctx, Shared, TurnEnd, say};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    async fn after_turn(ctx: &mut Ctx<'_>, _end: &TurnEnd) {
        let desk = desk(ctx.sh);
        if let Some(said) = desk.after(ctx.p).await {
            say(&ctx.sh.out, &said);
        }
    }
}

/// The driver's one desk.
#[derive(Default)]
struct Kept(Arc<Desk>);

fn desk(sh: &Shared) -> Arc<Desk> {
    sh.kept.of::<Kept>().0.clone()
}

/// The line was sent: the message of its turn, or None when there is none to begin (it was said why).
pub async fn begin(ctx: &mut Ctx<'_>, path: &str) -> Option<String> {
    match desk(ctx.sh).begin(ctx.p, path).await {
        Begun::Said(said) => {
            say(&ctx.sh.out, &said);
            None
        }
        Begun::Turn { said, message } => {
            if !said.is_empty() {
                say(&ctx.sh.out, &said);
            }
            Some(message)
        }
    }
}

/// A turn begins with this message, as the model reads it; `again`: the person asked an earlier question again.
pub async fn before(ctx: &mut Ctx<'_>, message: &str, again: bool) {
    let desk = desk(ctx.sh);
    if again && crate::conflicts::is_asked(message) {
        desk.again(ctx.p, message).await;
    }
    desk.before(ctx.p, message).await;
}

/// Whether the turn that runs, or has just ended, resolves conflicts.
pub fn working(sh: &Shared) -> bool {
    desk(sh).working()
}
