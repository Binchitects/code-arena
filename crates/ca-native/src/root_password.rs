//! sudo's password, asked when a command the person allowed to run as root needs it: a box at the top of the window
//! (VS Code's input box) that draws what is typed as dots, under the command it is for. Questions asked while one is
//! open wait their turn; one answered from another face or taken back (`root_password_done`) closes the box. Escape
//! answers it cancelled, and the command is not run.
//!
//! Messages: `root_password_here{}` out at start and with every `state` (this window can ask in private); `root_password{id,
//! command}` and `root_password_done{id}` in, the waiting ones in `state.root_passwords`; `root_password_answer{id,
//! password}` or `root_password_answer{id, cancel: true}` out. The password goes in that one message to the session,
//! which gives it to sudo alone.

use floem::reactive::{RwSignal, SignalUpdate, SignalWith};
use serde_json::{Value, json};

use crate::state::{Send, Ui};
use crate::widgets::quick;

/// A question, as the driver asked it: its id and the command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub id: u64,
    pub command: String,
}

impl Question {
    pub fn of(m: &Value) -> Option<Question> {
        Some(Question { id: m["id"].as_u64()?, command: m["command"].as_str().unwrap_or("").to_string() })
    }

    /// What the box says under it: the command whole on one line (a long one is cut at its middle), what the
    /// password is for, and that the model never sees it.
    pub fn prompt(&self) -> String {
        let one: String =
            self.command.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string();
        let shown = if one.chars().count() > 160 {
            let head: String = one.chars().take(100).collect();
            let tail: String = one.chars().skip(one.chars().count() - 50).collect();
            format!("{head} … {tail}")
        } else {
            one
        };
        format!("sudo asks for your password to run: {shown}. It goes to sudo only; the agent never sees it.")
    }
}

/// The answer the driver is sent.
pub fn answer(id: u64, password: Option<String>) -> Value {
    match password {
        Some(p) => json!({"type": "root_password_answer", "id": id, "password": p}),
        None => json!({"type": "root_password_answer", "id": id, "cancel": true}),
    }
}

/// The questions not answered yet, the first asked while the box is open; and which is asked now.
#[derive(Clone, Copy)]
struct RootPasswords {
    waiting: RwSignal<Vec<Question>>,
    asked: RwSignal<Option<u64>>,
}

impl crate::ext::State for RootPasswords {
    fn new(ui: Ui) -> RootPasswords {
        RootPasswords { waiting: ui.scope.create_rw_signal(Vec::new()), asked: ui.scope.create_rw_signal(None) }
    }
}

/// A question arrived: it waits after the others, once (one asked again by `state` is already here).
fn arrived(waiting: &mut Vec<Question>, q: Question) {
    if !waiting.iter().any(|w| w.id == q.id) {
        waiting.push(q);
    }
}

/// The next question waiting, in the box, when none is asked now.
fn next(ui: Ui, send: Send) {
    let st = ui.state::<RootPasswords>();
    if st.asked.with_untracked(Option::is_some) {
        return;
    }
    let Some(q) = st.waiting.with_untracked(|w| w.first().cloned()) else { return };
    st.asked.set(Some(q.id));
    let id = q.id;
    quick::input("Password for sudo").prompt(&q.prompt()).password().open(ui, move |typed| {
        let st = ui.state::<RootPasswords>();
        // Answered here, unless it was taken back meanwhile (then the box was closed for it, and nothing is sent).
        if st.asked.with_untracked(|a| *a == Some(id)) {
            send(answer(id, typed));
        }
        st.asked.set(None);
        st.waiting.update(|w| w.retain(|q| q.id != id));
        next(ui, send.clone());
    });
}

/// This window asks in private: the session is told once, at start.
pub fn register(_ui: Ui, send: &Send) {
    send(json!({"type": "root_password_here"}));
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = ui.state::<RootPasswords>();
    match m["type"].as_str().unwrap_or("") {
        "root_password" => {
            if let Some(q) = Question::of(m) {
                st.waiting.update(|w| arrived(w, q));
                next(ui, send.clone());
            }
            true
        }
        "root_password_done" => {
            let id = m["id"].as_u64().unwrap_or(0);
            st.waiting.update(|w| w.retain(|q| q.id != id));
            if st.asked.with_untracked(|a| *a == Some(id)) {
                // Closed for a question no longer asked: its answer is not sent.
                st.asked.set(None);
                quick::cancel(ui);
            }
            true
        }
        "state" => {
            // Said again with every state: a session that lost this window (it came back) asks it again.
            send(json!({"type": "root_password_here"}));
            let asked: Vec<Question> =
                m["root_passwords"].as_array().into_iter().flatten().filter_map(Question::of).collect();
            if !asked.is_empty() {
                st.waiting.update(|w| asked.into_iter().for_each(|q| arrived(w, q)));
                next(ui, send.clone());
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_says_the_command_on_one_line_and_the_answer_carries_only_the_password_or_a_cancel() {
        let q = Question::of(&json!({"type": "root_password", "id": 3, "command": "sudo apt\nupdate"})).expect("q");
        assert_eq!(q.id, 3);
        assert!(q.prompt().contains("sudo apt update"), "{}", q.prompt());
        let long = Question { id: 1, command: format!("sudo {}", "x".repeat(400)) };
        assert!(long.prompt().contains(" … "), "{}", long.prompt());
        assert_eq!(answer(3, Some("pw".into())), json!({"type": "root_password_answer", "id": 3, "password": "pw"}));
        assert_eq!(answer(3, None), json!({"type": "root_password_answer", "id": 3, "cancel": true}));
        let mut w = vec![q.clone()];
        arrived(&mut w, q);
        assert_eq!(w.len(), 1, "a question asked again by state waits once");
    }

    #[test]
    fn the_window_says_it_asks_with_every_state_so_a_session_that_lost_it_asks_it_again() {
        let ui = Ui::new();
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            std::rc::Rc::new(move |v: Value| sent.borrow_mut().push(v))
        };
        assert!(!take(ui, &json!({"type": "state", "root_passwords": []}), &send), "state is the others' too");
        assert_eq!(sent.borrow().as_slice(), [json!({"type": "root_password_here"})]);
    }
}
