//! A turn that Code Arena ended during (the window was closed, killed, or the machine went down), offered to the
//! person when its session is opened again: Continue goes on with it as the session's next turn, the model told which
//! of its calls gave no result. Nothing goes on unasked. The words are the terminal's (`session::cut_off`).
//!
//! Messages:
//! - `tasks{interrupted: true}`: the session's last turn is such a one. Left out otherwise.
//! - `turn_continue` [R]: goes on with it; answered by the turn that begins, or by `turn_continue{error}`.
//! - `turn_continue_dismiss` [T]: not offered again while this session is open here; answered by `tasks`.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Shared, TurnEnd, send};
use crate::session::cut_off;

/// This area in the driver.
pub struct Here;

/// Whether the session's last turn is offered: looked up once for a session, since `tasks` is said often.
#[derive(Default)]
struct Offer(std::sync::Mutex<Option<(String, bool)>>);

impl Offer {
    fn of(&self, session: &str, look: impl FnOnce() -> bool) -> bool {
        let mut o = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match o.as_ref() {
            Some((s, offered)) if s == session => *offered,
            _ => o.insert((session.to_string(), look())).1,
        }
    }

    fn over(&self, session: &str) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((session.to_string(), false));
    }
}

fn offer(sh: &Shared) -> std::sync::Arc<Offer> {
    sh.kept.of::<Offer>()
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("turn_continue", Rule::Refuse("go on with the turn that was cut off")),
        ("turn_continue_dismiss", Rule::Turn),
    ];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if crate::ide_ext::kind(m) != "turn_continue_dismiss" {
            return false;
        }
        offer(sh).over(&sh.session);
        send(&sh.out, crate::ide::tasks(sh));
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        if crate::ide_ext::kind(m) != "turn_continue" {
            return false;
        }
        if let Err(why) = cut_off::go_on(ctx.p).await {
            send(&ctx.sh.out, json!({"type": "turn_continue", "error": why}));
        }
        offer(ctx.sh).over(&ctx.sh.session);
        send(&ctx.sh.out, crate::ide::tasks(ctx.sh));
        true
    }

    /// Any turn begun is what the session goes on with.
    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        offer(ctx.sh).over(&ctx.sh.session);
    }

    async fn after_turn(ctx: &mut Ctx<'_>, _end: &TurnEnd) {
        offer(ctx.sh).over(&ctx.sh.session);
    }

    fn tasks(sh: &Shared, v: &mut Value) {
        let look = || sh.store.lock().is_ok_and(|s| cut_off::last_turn_was(&s, &sh.session));
        if offer(sh).of(&sh.session, look) {
            v["interrupted"] = json!(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offer_is_looked_up_once_for_a_session_and_is_over_once_answered() {
        let o = Offer::default();
        assert!(o.of("s1", || true));
        assert!(o.of("s1", || panic!("looked up again")));
        o.over("s1");
        assert!(!o.of("s1", || true));
        assert!(!o.of("s2", || false), "another session has its own");
        assert!(o.of("s1", || true));
    }
}
