//! What a face is told of what the session had when Code Arena ended last (`session::left`), and what is typed in a
//! face's box and not sent, kept for the session so that it is there again after a restart.
//!
//! Messages:
//! - `keep_draft{text}` [T]: what is in the box now (empty: nothing).
//! - `draft{text}`: after `state`, to the face that asked: what was last typed for this session, for an empty box.
//! - `notice{text}`: after `state` too: what still waited, looped, was watched or ran, and the command that has it. The
//!   messages' has `of: "queued"`: a face that shows the queue (`queue{held: "left"}`) leaves it out.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Rule, Shared, send_to};
use crate::session::left;

/// This area in the driver.
pub struct Here;

/// The words last typed that are not written yet, with their session.
#[derive(Default)]
struct Typed(Mutex<Option<(String, String)>>);

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("keep_draft", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if crate::ide_ext::kind(m) != "keep_draft" {
            return false;
        }
        let Some(text) = m["text"].as_str() else { return true };
        let typed = sh.kept.of::<Typed>();
        *typed.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((sh.session.clone(), text.to_string()));
        // Written off the loop, as the look is: a slow disk holds no turn. Whoever writes takes the newest, with the
        // store held, so an older one never lands after it.
        let store = sh.store.clone();
        let write = move |typed: Arc<Typed>| {
            let Ok(s) = store.lock() else { return };
            let newest = typed.0.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((session, text)) = newest {
                left::keep_draft(&s, &session, &text);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(move || write(typed))),
            Err(_) => write(typed),
        }
        true
    }
}

/// What a face that has just been sent the thread is told besides.
pub fn greet(out: &broadcast::Sender<String>, face: Option<u64>, sh: &Shared) {
    let Ok(s) = sh.store.lock() else { return };
    let (draft, notices) = (left::draft(&s, &sh.session), left::notices(&s, &sh.session));
    drop(s);
    if let Some(text) = draft {
        send_to(out, face, json!({"type": "draft", "text": text}));
    }
    if let Some(v) = crate::ide_chat::queue::left_notice(sh) {
        send_to(out, face, v);
    }
    for text in notices {
        send_to(out, face, json!({"type": "notice", "text": text}));
    }
}
