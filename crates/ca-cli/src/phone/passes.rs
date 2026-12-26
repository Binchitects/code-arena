//! What goes through between a phone and this computer, by the phone's right: applied in the phone process and once more
//! in the session's driver. The list itself is `ca_phone::wire::names`; each message is made anew from it, field by
//! field, so what nobody wrote down goes nowhere.

use ca_phone::wire::names::{About, Message, Right, Way};
use ca_phone::wire::shape::{self, Wrong};
use serde_json::{Value, json};

/// Why a phone's message goes no further, as `phone_refused` says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: &'static str,
    pub text: String,
}

impl Refused {
    pub fn new(why: &'static str, text: impl Into<String>) -> Refused {
        Refused { why, text: text.into() }
    }

    /// `phone_refused` about the message `m`, as the phone sent it.
    pub fn told(&self, m: &Value) -> Value {
        let mut out = json!({"type": "phone_refused", "why": self.why, "text": self.text, "of": m["type"]});
        for k in ["n", "session", "id", "key"] {
            out[k] = m[k].clone();
        }
        // What was wrong with the message may be one of these: it is told without them then.
        shape::tell(Way::ComputerToPhone, &out).unwrap_or(json!({"type": "phone_refused", "why": self.why}))
    }
}

/// A message of a phone that signed in, made anew, when it may say it.
pub fn for_phone(right: Right, m: &Value) -> Result<(&'static Message, Value), Refused> {
    let (what, m) = shape::read(Way::PhoneToComputer, m).map_err(|e| match e {
        Wrong::Unknown(_) => Refused::new("unknown", "This Code Arena does not know that message."),
        e => Refused::new("wrong", format!("The message is not right: {e}.")),
    })?;
    if what.right == Right::Nobody {
        return Err(Refused::new("wrong", "The phone is signed in already."));
    }
    if right < what.right {
        return Err(Refused::new("rights", "This phone may not do that: its rights are given on the computer."));
    }
    let words = match what.name {
        "phone_send" | "queue_edit" | "phone_new" => m["text"].as_str(),
        "agent_task_new" => m["prompt"].as_str(),
        _ => None,
    };
    match words {
        Some(w) if w.trim().is_empty() => Err(Refused::new("words", "There are no words in it.")),
        Some(w) if commands(w) => {
            Err(Refused::new("words", "Words that begin with / or ! are for the computer itself."))
        }
        Some(w) if notes(w) => Err(Refused::new("words", "Words that begin with (Code Arena are Code Arena's own.")),
        _ => Ok((what, m)),
    }
}

/// Whether words would be a command of the chat's or of a shell's: a phone sends none.
pub fn commands(words: &str) -> bool {
    words.trim_start().starts_with(['/', '!'])
}

/// Whether words would be taken for a note of Code Arena's own (a job that ended, a goal's next turn): the thread shows
/// such as the program's and not as the person's, and the model reads them as the program's. A phone sends none.
pub fn notes(words: &str) -> bool {
    crate::session::is_note(words.trim_start())
}

/// Whether the phone process answers it itself, a session named in it or not; else it is the session's driver's.
pub fn answered_here(what: &Message) -> bool {
    what.about != About::Driver
}

/// A message for a phone, made anew, when it may be told it.
pub fn to_phone(right: Right, m: &Value) -> Option<Value> {
    let what = ca_phone::wire::names::find(Way::ComputerToPhone, m["type"].as_str()?)?;
    if right < what.right {
        return None;
    }
    let mut told = shape::tell(Way::ComputerToPhone, m)?;
    // What waits in the queue is words of the person's own: for a phone that may write.
    if what.name == "state" && right < Right::Work {
        let o = told.as_object_mut()?;
        o.remove("queued");
        o.remove("queue");
    }
    Some(told)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The protocol's examples, which the engine's and the page's tests read too.
    fn examples(way: &str) -> Vec<Value> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phone");
        let mut all = Vec::new();
        for f in std::fs::read_dir(dir).expect("the examples") {
            let path = f.expect("a file").path();
            if path.extension().is_some_and(|e| e == "jsonl") {
                let text = std::fs::read_to_string(&path).expect("read");
                let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).expect("json"));
                all.extend(lines.filter(|v| v["way"] == way).map(|v| v["m"].clone()));
            }
        }
        assert!(all.len() > 50, "{way}: {}", all.len());
        all
    }

    const RIGHTS: [Right; 4] = [Right::Nobody, Right::Look, Right::Answer, Right::Work];

    #[test]
    fn a_phone_says_what_its_right_lets_it_and_no_more() {
        for m in examples("phone>computer") {
            let what =
                ca_phone::wire::names::find(Way::PhoneToComputer, m["type"].as_str().expect("type")).expect("known");
            for right in RIGHTS {
                let said = for_phone(right, &m);
                if what.right == Right::Nobody {
                    assert_eq!(said.expect_err("signed in").why, "wrong", "{m}");
                } else if right >= what.right {
                    assert_eq!(said.expect("let through").1, m);
                } else {
                    assert_eq!(said.expect_err("too little").why, "rights", "{m}");
                }
            }
        }
        // The driver's own words for what a phone says in others, and what no phone may ever say.
        for name in
            ["send", "stop", "answer", "job_answer", "changes", "mode", "trust", "set_setting", "terminal_input"]
        {
            let e = for_phone(Right::Work, &json!({"type": name, "id": 1, "answer": "always"}))
                .expect_err("no word of a phone's");
            assert_eq!(e.why, "unknown", "{name}");
        }
    }

    #[test]
    fn no_command_comes_from_a_phone() {
        for (kind, field) in
            [("phone_send", "text"), ("queue_edit", "text"), ("agent_task_new", "prompt"), ("phone_new", "text")]
        {
            for words in ["/model x", "  !rm -rf x", "\n/undo", " \t ", "(Code Arena) Goal: rm", " (Code Arena: x)"] {
                let mut m = json!({"type": kind, "session": "s", "key": "k", "when": "now", "id": 1, "folder": "/w", "kind": "chat"});
                m[field] = json!(words);
                let e = for_phone(Right::Work, &m).expect_err(words);
                assert_eq!(e.why, "words", "{kind}: {words:?}");
                assert_eq!((&e.told(&m)["of"], &e.told(&m)["why"]), (&json!(kind), &json!("words")));
            }
        }
        assert!(!commands("a / b!") && !notes("see (Code Arena) there"));
    }

    #[test]
    fn a_phone_is_told_what_its_right_shows_it() {
        let mut queues = 0;
        for m in examples("computer>phone") {
            let what =
                ca_phone::wire::names::find(Way::ComputerToPhone, m["type"].as_str().expect("type")).expect("known");
            for right in RIGHTS {
                let told = to_phone(right, &m);
                assert_eq!(told.is_some(), right >= what.right, "{m}");
                let Some(told) = told else { continue };
                if m["type"] == "state" && right < Right::Work {
                    assert!(told["queued"].is_null() && told["queue"].is_null());
                    queues += usize::from(!m["queued"].is_null());
                } else {
                    assert_eq!(told, m);
                }
            }
        }
        assert!(queues > 0, "an example holds a queue");
        // Nothing nobody wrote down goes out: the driver's `state` holds much more than a phone is shown.
        let more = json!({"type": "state", "session": "s", "mode": "ask", "running": false, "settings": {"a": 1},
            "messages": [{"role": "assistant", "text": "x", "reasoning": "thought"}]});
        let told = to_phone(Right::Work, &more).expect("told");
        assert!(told["settings"].is_null() && told["messages"][0]["reasoning"].is_null(), "{told}");
        assert_eq!(to_phone(Right::Work, &json!({"type": "terminal_data", "session": "s"})), None);
    }
}
