//! The driver's notices to a person who is not looking (`push`): a turn, or a goal's turns together, that waits for them,
//! ended or failed. Only the push: the window says its own on the desktop, from the same messages.
//!
//! - `in_front{front}` [T]: a face says whether the person is at it: its window in front and used lately. It says so when
//!   it starts and whenever that changes, and the face judges it. Optional: of a face that never says, nobody knows, and
//!   the person is told.
//!
//! With several faces the person is there when one of them says so. A face that leaves (`bye`) is no longer counted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;
use zeroize::Zeroizing;

use crate::ide_ext::{Area, Ctx, Rule, Shared, TurnEnd, kind};
use crate::push::teller::{Teller, Waiting};
use crate::push::{Sender, What};

/// The faces that said whether the person is at them.
#[derive(Default)]
struct Faces(Mutex<HashMap<u64, bool>>);

impl Faces {
    fn said(&self, face: u64, front: Option<bool>) {
        if let Ok(mut f) = self.0.lock() {
            match front {
                Some(front) => f.insert(face, front),
                None => f.remove(&face),
            };
        }
    }

    /// None: no face here says.
    fn away(&self) -> Option<bool> {
        let f = self.0.lock().ok()?;
        (!f.is_empty()).then(|| !f.values().any(|front| *front))
    }
}

/// The driver's notices, kept for as long as it runs.
pub(crate) struct Notices {
    faces: Arc<Faces>,
    teller: Arc<Teller>,
}

impl Default for Notices {
    fn default() -> Notices {
        let faces = Arc::new(Faces::default());
        let looks = faces.clone();
        // One that could not be sent is the log's to know, once.
        let teller = Teller::new(Arc::new(move || looks.away()), |why| crate::log::line(&why));
        Notices { faces, teller: Arc::new(teller) }
    }
}

impl Notices {
    /// Something of the turn waits for the person, for as long as what this gives is held.
    pub(crate) fn waits(&self) -> Waiting {
        self.teller.waits()
    }
}

fn sender(sh: &Shared) -> Option<Sender> {
    Sender::of(&sh.settings, &sh.paths.config, sh.workspace.root(), false)
}

/// A job's question waits (a loop's run, a background task), whether a turn runs or not.
pub(crate) fn job_waits(sh: &Shared) -> Waiting {
    sh.kept.of::<Notices>().teller.waits_by(sender(sh))
}

/// The settings as they are by now: a watch lasts longer than the turn it began in.
fn sender_now(sh: &Shared) -> Option<Sender> {
    Sender::of(&crate::ide_settings::current(sh), &sh.paths.config, sh.workspace.root(), false)
}

/// The question before a watch's push waits (`ide_pr_watch`), after a turn that began then.
pub(crate) fn waits_since(sh: &Shared, began: Instant) -> Waiting {
    sh.kept.of::<Notices>().teller.waits_since(sender_now(sh), began)
}

/// That turn led to no question: the watch has ended with work left.
pub(crate) fn unasked(sh: &Shared, began: Instant) {
    sh.kept.of::<Notices>().teller.over_since(sender_now(sh), What::Unfinished, began);
}

/// A face's message, as the driver reads it, first. One with no number is the only face there is.
pub(crate) fn seen(sh: &Shared, face: Option<u64>, m: &Value) {
    let face = face.unwrap_or(0);
    match kind(m) {
        "in_front" => {
            if let Some(front) = m["front"].as_bool() {
                sh.kept.of::<Notices>().faces.said(face, Some(front));
            }
        }
        "bye" => sh.kept.of::<Notices>().faces.said(face, None),
        _ => {}
    }
}

/// A turn ended. `goes_on`: another begins by itself (a goal's next, what the person sent meanwhile).
pub(crate) fn ended(sh: &Shared, end: &TurnEnd, goes_on: bool) {
    let what = match (&end.outcome, &end.error) {
        // A watched check's fix goes on in the question before its push, which tells of itself.
        _ if crate::ide_pr_watch::offers(sh) => None,
        _ if end.stopped => None,
        (Some(o), _) => Some(What::of_turn(o, &sh.goals.get())),
        (None, Some(_)) => Some(What::Failed),
        (None, None) => None,
    };
    sh.kept.of::<Notices>().teller.ended(what, goes_on);
}

/// The driver waits for what the faces say: a run that was to go on, and did not, is over.
pub(crate) fn rests(sh: &Shared) {
    sh.kept.of::<Notices>().teller.rests();
}

/// Who asks for a password or a sign-in, with the person told when it waits.
pub(crate) struct Told<T: ?Sized> {
    teller: Arc<Teller>,
    asks: Arc<T>,
}

impl<T: ?Sized> Told<T> {
    pub(crate) fn new(sh: &Shared, asks: Arc<T>) -> Told<T> {
        Told { teller: sh.kept.of::<Notices>().teller.clone(), asks }
    }
}

#[async_trait::async_trait]
impl ca_tools::root::Password for Told<dyn ca_tools::root::Password> {
    async fn ask(&self, command: &str) -> Option<Zeroizing<String>> {
        let _told = self.teller.waits();
        self.asks.ask(command).await
    }
}

#[async_trait::async_trait]
impl ca_tools::vm::login::Login for Told<dyn ca_tools::vm::login::Login> {
    async fn ask(&self, a: &ca_tools::vm::login::Ask) -> Option<ca_tools::vm::login::Signed> {
        let _told = self.teller.waits();
        self.asks.ask(a).await
    }
}

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("in_front", Rule::Turn)];

    fn shared(_sh: &Shared, _m: &Value) -> bool {
        // Taken as the driver reads it ([`seen`]), which knows the face.
        true
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        ctx.sh.kept.of::<Notices>().teller.begins(sender(ctx.sh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_person_is_there_when_one_face_says_so_and_nobody_knows_with_none_that_says() {
        let f = Faces::default();
        assert_eq!(f.away(), None);
        f.said(1, Some(false));
        assert_eq!(f.away(), Some(true));
        f.said(2, Some(true));
        assert_eq!(f.away(), Some(false), "they are at the other one");
        f.said(2, None);
        assert_eq!(f.away(), Some(true), "that one left");
        f.said(1, None);
        assert_eq!(f.away(), None);
    }
}
