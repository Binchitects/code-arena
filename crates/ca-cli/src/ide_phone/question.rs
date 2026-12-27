//! A call that waits for the person, kept whole beside the question the faces show: what a phone allows is the call
//! itself, so what it is asked with is one string (`phone_ask.body`), written once here, and a yes names that string by
//! its SHA-256. Nothing is written, hashed or cut before a phone asks for it.

use std::sync::{Arc, OnceLock};

use ca_agent::Question;
use ca_phone::wire::limits::BODY;
use ca_phone::wire::names::{BODY_FIELDS, Field, Kind};
use ca_phone::wire::shape::cut;
use ca_phone::wire::texts;
use serde_json::{Value, json};

use crate::ide_jobs::now_ms;
use crate::phone::passes::Refused;

/// The most lines of an edit's change that go with a question: the call's own arguments are there whole.
const CHANGED: usize = 400;

/// Whose a question is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum From {
    Turn,
    /// A background task's, or a loop's run's: the job's id.
    Job(String),
}

/// A question as it is asked, with nothing of it left out.
pub(crate) struct Whole {
    from: From,
    tool: String,
    subject: String,
    title: String,
    arguments: Value,
    /// Of an edit, what it would change, a line each.
    change: Vec<String>,
    risk: Value,
    timeless: bool,
    background: bool,
    computer_only: bool,
    asked: u64,
    told: OnceLock<Told>,
}

/// Whether a call is allowed at the computer alone: a picture of its screen, which can show anything and which only who
/// sits before it sees. A phone is told that it waits there, and can deny it.
pub(crate) fn computer_only(tool: &str) -> bool {
    tool == ca_tools::screen::NAME
}

/// Why a phone's yes to such a call is not taken: `failed`, whose words every app shows as they come.
pub(crate) fn at_the_computer() -> Refused {
    Refused::new("failed", "A picture of the computer's screen is allowed on the computer alone: it still waits there.")
}

/// The string phones are told, as it was written.
pub(crate) struct Told {
    pub body: String,
    /// Its SHA-256, in hex digits.
    pub of: String,
    /// It was too long and is not whole.
    pub cut: bool,
}

/// Whose session the question is asked in, and where.
pub(crate) struct Place<'a> {
    pub session: &'a str,
    pub folder: &'a str,
    pub chat: Option<&'a str>,
    pub computer: &'a str,
}

impl Whole {
    /// `change`: with what an edit would change, which is worked out of its files. Without it a phone still has the
    /// call whole.
    pub fn of(q: &Question<'_>, from: From, change: bool) -> Arc<Whole> {
        Arc::new(Whole {
            from,
            tool: q.tool.into(),
            subject: q.subject.into(),
            title: q.title.into(),
            arguments: q.arguments.clone(),
            change: if change { crate::chat::asked_change(q, CHANGED) } else { Vec::new() },
            risk: q.risk.map_or(Value::Null, |r| {
                let mut v = json!(r);
                v["words"] = json!(r.line());
                v
            }),
            timeless: q.timeless,
            background: q.background,
            computer_only: computer_only(q.tool),
            asked: now_ms(),
            told: OnceLock::new(),
        })
    }

    /// The name question number `n` goes by wherever a phone is told of it.
    pub fn id(&self, n: u64) -> String {
        match &self.from {
            From::Turn => format!("turn:{n}"),
            From::Job(job) => format!("job:{job}:{n}"),
        }
    }

    /// Whether it is allowed at the computer alone.
    pub fn computer_only(&self) -> bool {
        self.computer_only
    }

    /// The job it is asked by, when it is no turn's.
    pub fn job(&self) -> Option<&str> {
        match &self.from {
            From::Turn => None,
            From::Job(job) => Some(job),
        }
    }

    /// The string, when a phone was told it.
    pub fn was_told(&self) -> Option<&Told> {
        self.told.get()
    }

    /// The string, written the first time it is asked for and never again. `task`: the job's title.
    pub fn told(&self, n: u64, place: &Place<'_>, task: Option<&str>) -> &Told {
        self.told.get_or_init(|| {
            let (body, cut) = self.written(n, place, task);
            Told { of: hex(&texts::of_body(&body)), body, cut }
        })
    }

    fn written(&self, n: u64, place: &Place<'_>, task: Option<&str>) -> (String, bool) {
        let most = |name: &str| {
            let is = |f: &&Field| f.name == name;
            match BODY_FIELDS.iter().find(is).map(|f| &f.kind) {
                Some(Kind::Text(n) | Kind::Json(n)) => *n,
                _ => usize::MAX,
            }
        };
        let text = |name: &str, t: &str| json!(cut(t, most(name)));
        let mut v = json!({"v": 1, "id": self.id(n), "session": place.session,
            "computer": text("computer", place.computer), "folder": text("folder", place.folder)});
        if let Some(chat) = place.chat.filter(|c| !c.is_empty()) {
            v["chat"] = text("chat", chat);
        }
        v["from"] = json!(if self.from == From::Turn { "turn" } else { "job" });
        if let Some(task) = task.filter(|t| !t.is_empty()) {
            v["task"] = text("task", task);
        }
        v["tool"] = text("tool", &self.tool);
        if !self.subject.is_empty() {
            v["subject"] = text("subject", &self.subject);
        }
        if !self.title.is_empty() {
            v["title"] = text("title", &self.title);
        }
        v["arguments"] = self.arguments.clone();
        if !self.change.is_empty() {
            v["change"] = json!({"lines": self.change});
        }
        let risk = !self.risk.is_null() && self.risk.to_string().len() <= most("risk");
        if risk {
            v["risk"] = self.risk.clone();
        }
        if self.timeless {
            v["timeless"] = json!(true);
        }
        if self.background {
            v["background"] = json!(true);
        }
        if self.computer_only {
            v["computer_only"] = json!(true);
        }
        v["asked"] = json!(self.asked);
        // What was shortened above is part of what is allowed: it is not whole then, and no yes is taken for it.
        let short = self.tool.len() > most("tool")
            || self.subject.len() > most("subject")
            || self.title.len() > most("title")
            || (!risk && !self.risk.is_null());
        let body = v.to_string();
        if !short && body.len() <= BODY {
            return (body, false);
        }
        v["cut"] = json!(true);
        // Its texts shorter and shorter, till it fits: it is there to be read, and to be denied.
        for longest in [usize::MAX, 32 * 1024, 4 * 1024, 512, 64] {
            for k in ["subject", "arguments", "change"] {
                if let Some(part) = v.get_mut(k) {
                    *part = shorter(part, longest);
                }
            }
            let body = v.to_string();
            if body.len() <= BODY {
                return (body, true);
            }
        }
        // Thousands of small parts.
        if let Some(o) = v.as_object_mut() {
            o.remove("change");
            o.insert("arguments".into(), json!({}));
        }
        (v.to_string(), true)
    }
}

/// Each text in it no longer than `most` bytes.
fn shorter(v: &Value, most: usize) -> Value {
    match v {
        Value::String(s) => json!(cut(s, most)),
        Value::Array(a) => a.iter().map(|v| shorter(v, most)).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), shorter(v, most))).collect()),
        other => other.clone(),
    }
}

/// Bytes in hex digits.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place<'_> = Place { session: "s1", folder: "/w/shop", chat: Some("Fix it"), computer: "PC" };

    fn whole(args: &Value, subject: &str, from: From) -> Arc<Whole> {
        Whole::of(&Question::new("run_shell", subject, "Run a command?", args), from, true)
    }

    #[test]
    fn a_question_is_written_once_with_the_fields_the_protocol_has_and_the_call_whole() {
        let args = json!({"command": "npm test", "deep": {"list": [1, "é\"\\\n"]}});
        let q = whole(&args, "npm test", From::Turn);
        assert!(q.was_told().is_none(), "nothing is written before it is asked for");
        let told = q.told(7, &PLACE, None);
        let v: Value = serde_json::from_str(&told.body).expect("json");
        assert_eq!((v["id"].as_str(), v["from"].as_str()), (Some("turn:7"), Some("turn")));
        assert_eq!(v["arguments"], args);
        assert_eq!((&v["chat"], &v["computer"], told.cut), (&json!("Fix it"), &json!("PC"), false));
        assert_eq!(told.of, hex(&texts::of_body(&told.body)));
        for name in v.as_object().expect("an object").keys() {
            assert!(BODY_FIELDS.iter().any(|f| f.name == name), "{name} is no field of a question's string");
        }
        for f in BODY_FIELDS.iter().filter(|f| f.must) {
            assert!(!v[f.name].is_null(), "{}", f.name);
        }
        let other = Place { session: "s2", ..PLACE };
        assert_eq!(q.told(8, &other, None).body, told.body, "never written again");
        let job = whole(&args, "x", From::Job("sub-agent:2".into()));
        let v: Value = serde_json::from_str(&job.told(3, &PLACE, Some("Tidy")).body).expect("json");
        assert_eq!((&v["id"], &v["from"], &v["task"]), (&json!("job:sub-agent:2:3"), &json!("job"), &json!("Tidy")));
        assert_eq!(job.job(), Some("sub-agent:2"));
        assert!(!job.computer_only() && v.get("computer_only").is_none());
    }

    #[test]
    fn a_picture_of_the_screen_is_marked_as_the_computers_to_allow_whoever_asks_for_it() {
        for from in [From::Turn, From::Job("sub-agent:2".into())] {
            let args = json!({"what": "window"});
            let q = Whole::of(&Question::new("screenshot", "one window", "Take a picture?", &args), from, true);
            let told = q.told(1, &PLACE, None);
            let v: Value = serde_json::from_str(&told.body).expect("json");
            assert!(q.computer_only() && v["computer_only"] == true && !told.cut, "{v}");
        }
        // The page of a browser and a machine's screen are not the person's.
        for tool in ["browser_screenshot", "vm_screenshot", "run_shell"] {
            assert!(!computer_only(tool), "{tool}");
        }
    }

    #[test]
    fn one_too_long_is_cut_says_so_and_still_fits() {
        let long = json!({"content": "é\"".repeat(BODY)});
        let many = json!({"list": vec!["x"; BODY]});
        for (args, subject) in [(&long, "a.txt"), (&many, "a.txt"), (&json!({}), &"y".repeat(BODY + 1) as &str)] {
            let q = whole(args, subject, From::Turn);
            let told = q.told(1, &PLACE, None);
            assert!(told.cut && told.body.len() <= BODY, "{}", told.body.len());
            let v: Value = serde_json::from_str(&told.body).expect("json");
            assert_eq!(v["cut"], true);
        }
        // A title that would be shortened makes it one that is not whole.
        let title = "t".repeat(5000);
        let q = Whole::of(&Question::new("run_shell", "ls", &title, &json!({})), From::Turn, false);
        assert!(q.told(1, &PLACE, None).cut);
    }
}
