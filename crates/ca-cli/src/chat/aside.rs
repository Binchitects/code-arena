//! `/best`, `/upgrade` and `/test-strength` in this terminal (`crate::aside`): their steps are said while they work,
//! a question is answered on a line of its own, and Ctrl+C stops them, which leaves nothing half done.

use std::sync::Arc;

use super::pr::line;
use super::{Keys, Working};
use crate::app::App;
use crate::aside::{self, Desk, Person, Put};
use crate::forge::visible;
use crate::session::Prepared;
use crate::ui::{self, Ui};

enum Next {
    Done(aside::Ended),
    Asked(Put),
}

/// Runs it to its end. `typed` is the whole line, `name` and `words` its parts.
pub(super) async fn run(
    (name, words, typed): (&str, &str, &str),
    p: &mut Prepared,
    app: &App,
    ui: Ui,
    keys: &mut Keys<'_>,
    mut working: Working<'_>,
) {
    let work = match aside::read(name, words) {
        Ok(w) => w,
        Err(how) => return ui.say(&how),
    };
    let (person, mut put) = Person::there();
    let stop: Arc<ca_agent::task::Stop> = Arc::default();
    let mut desk = Desk { p, app, ui, person, stop: stop.clone(), line: typed.to_string() };
    let doing = aside::run(work, &mut desk);
    tokio::pin!(doing);
    loop {
        let next = async {
            tokio::select! {
                biased;
                done = &mut doing => Next::Done(done),
                Some(q) = put.recv() => Next::Asked(q),
            }
        };
        match keys.while_working(next, working.again()).await {
            Some(Next::Done(done)) => return ui.say(&visible(&done.said)),
            Some(Next::Asked(q)) => {
                ui::out("\x07");
                ui.say(&visible(&q.text));
                let said = line(keys.keys, "").await;
                let _ = q.answer.send(said);
            }
            None => {
                // A permission question it waited on is let go with it.
                if let Ok(mut waiting) = working.pending.lock() {
                    waiting.take();
                }
                if stop.asked() {
                    return ui.say(&ui.yellow("Stopped."));
                }
                ui.say(&ui.yellow("Stopping: what was made for it is taken away."));
                stop.ask();
            }
        }
    }
}
