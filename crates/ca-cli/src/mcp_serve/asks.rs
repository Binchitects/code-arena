//! The questions of a served task, put to the client's person as forms (`elicitation/create`). A client that cannot
//! show one, or whose person does not answer in time, leaves the question unanswered: the call is then refused with
//! words, and no later question of that task is waited for.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ca_agent::ask_person::{Ask, Asking, Reply, Said, fitted};
use ca_agent::{Answer, Approver, Question};
use serde_json::{Map, Value, json};

use crate::acp_serve::wire::Out;

/// How long a person is waited for.
const WAIT: Duration = Duration::from_secs(600);

pub struct Asks {
    out: Out,
    /// Somebody answers, as far as is known.
    here: AtomicBool,
    /// Whether the client shows forms at all.
    shows: bool,
    wait: Duration,
    /// The task's session, once it is made: the list of all sessions says that it waits.
    session: OnceLock<String>,
    /// Held while one waits: sub-agents that work together ask one after another.
    one: tokio::sync::Mutex<()>,
}

impl Asks {
    pub fn new(out: Out, shows: bool) -> Asks {
        Asks { out, here: AtomicBool::new(shows), shows, wait: WAIT, session: OnceLock::new(), one: Default::default() }
    }

    pub fn are_of(&self, session: &str) {
        let _ = self.session.set(session.to_string());
    }

    /// The form's answer: `None` when nobody can be asked or nobody answered in time.
    async fn form(&self, message: String, properties: Map<String, Value>, required: &[&str]) -> Option<Value> {
        let _one = self.one.lock().await;
        if !self.here.load(Ordering::SeqCst) {
            return None;
        }
        let _waits = self.session.get().map(|s| ca_session::live::asks_in(s));
        // The kind of form is left out: it is the only one an older client knows, and the default of the others.
        let schema = json!({"type": "object", "properties": properties, "required": required});
        let asked = json!({"message": message, "requestedSchema": schema});
        let asked = self.out.ask_or_take_back("elicitation/create", asked, "notifications/cancelled");
        match tokio::time::timeout(self.wait, asked).await {
            Ok(v) if v["action"].is_string() => Some(v),
            // An error, or no answer in time: the next question would fare no better.
            _ => {
                self.here.store(false, Ordering::SeqCst);
                None
            }
        }
    }
}

/// What would hide or redraw text around it (a control character, one that turns the direction, a space of no width) is
/// spelled out: the client may show the form in a terminal, and what is said yes to must be what is seen.
fn spelled(text: &str) -> String {
    let hides = |c: char| {
        (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
                | '\u{061c}' | '\u{e0000}'..='\u{e007f}')
    };
    text.chars().map(|c| if hides(c) { c.escape_unicode().to_string() } else { c.to_string() }).collect()
}

/// The whole of what is asked about: nothing the person says yes to is cut.
fn words(q: &Question<'_>) -> String {
    let mut s = format!("Code Arena asks: {}\n\n{} {}", q.title, q.tool, q.subject);
    if let Some(r) = q.risk {
        s.push_str(&format!("\n\n{}", r.line()));
    }
    // A command is its subject; an edit's text and another tool's arguments are not in it.
    if q.tool != "run_shell"
        && let Ok(all) = serde_json::to_string_pretty(q.arguments)
    {
        s.push_str(&format!("\n\n{all}"));
    }
    spelled(&s)
}

/// Anything but a plain yes is a no, and there is no "always": a yes is for the one call.
fn answer_of(v: &Value) -> Answer {
    if v["action"] == "accept" && v["content"]["answer"] == "yes" { Answer::Yes } else { Answer::No }
}

/// The agent's questions as one flat form: a choice, or a tick for each option where several may be picked, and a line
/// for other words.
fn fields(questions: &[Ask]) -> (String, Map<String, Value>) {
    let mut message = String::from("Code Arena asks:");
    let mut fields = Map::new();
    for (i, q) in questions.iter().enumerate() {
        let n = i + 1;
        message.push_str(&format!("\n\n{n}. {}", q.question));
        for (j, o) in q.options.iter().enumerate() {
            let what = o.description.as_deref().map(|d| format!(": {d}")).unwrap_or_default();
            message.push_str(&format!("\n- {}{what}", o.label));
            if q.multi {
                fields.insert(format!("q{n}_{}", j + 1), json!({"type": "boolean", "title": o.label}));
            }
        }
        if !q.multi {
            let labels: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
            fields.insert(format!("q{n}"), json!({"type": "string", "title": q.header, "enum": labels}));
        }
        let other = json!({"type": "string", "title": format!("{}: in your own words", q.header)});
        fields.insert(format!("q{n}_words"), other);
    }
    (message, fields)
}

fn replies(questions: &[Ask], v: &Value) -> Reply {
    if v["action"] != "accept" {
        return Reply::Skipped;
    }
    let c = &v["content"];
    let said: Vec<Said> = questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let n = i + 1;
            let ticked = |j: usize| c[format!("q{n}_{}", j + 1)] == true;
            let picked = q
                .options
                .iter()
                .enumerate()
                .filter(|(j, o)| if q.multi { ticked(*j) } else { c[format!("q{n}")] == o.label.as_str() })
                .map(|(_, o)| o.label.clone())
                .collect();
            Said { picked, text: c[format!("q{n}_words")].as_str().map(String::from) }
        })
        .collect();
    fitted(questions, &said)
}

#[async_trait::async_trait]
impl Approver for Asks {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let mut p = Map::new();
        p.insert("answer".into(), json!({"type": "string", "title": "Allow it?", "enum": ["no", "yes"]}));
        Some(answer_of(&self.form(words(q), p, &["answer"]).await?))
    }

    async fn question(&self, q: &Asking<'_>) -> Reply {
        let (message, fields) = fields(q.questions);
        match self.form(message, fields, &[]).await {
            Some(v) => replies(q.questions, &v),
            None => Reply::Nobody,
        }
    }

    fn has_a_person(&self) -> bool {
        self.here.load(Ordering::SeqCst)
    }

    fn shows_questions(&self) -> bool {
        self.shows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_agent::ask_person::Choice;

    fn question(args: &Value) -> Question<'_> {
        Question {
            tool: "write_file",
            subject: "a.txt",
            title: "Write this file?",
            arguments: args,
            always: Some("Always"),
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        }
    }

    #[test]
    fn only_a_plain_yes_is_one() {
        assert_eq!(answer_of(&json!({"action": "accept", "content": {"answer": "yes"}})), Answer::Yes);
        for v in [
            json!({"action": "accept", "content": {"answer": "always"}}),
            json!({"action": "accept"}),
            json!({"action": "decline", "content": {"answer": "yes"}}),
            json!({"action": "cancel"}),
        ] {
            assert_eq!(answer_of(&v), Answer::No, "{v}");
        }
    }

    #[test]
    fn a_question_shows_all_it_asks_about() {
        let args = json!({"path": "a.txt", "content": "the whole text"});
        let w = words(&question(&args));
        assert!(w.contains("write_file a.txt") && w.contains("the whole text"), "{w}");
        let args = json!({"command": "x"});
        let q = Question { tool: "run_shell", subject: "rm -r x\r\u{1b}[2Kls\u{202e}\nls", ..question(&args) };
        assert!(words(&q).ends_with("run_shell rm -r x\\u{d}\\u{1b}[2Kls\\u{202e}\nls"), "{}", words(&q));
    }

    #[tokio::test]
    async fn a_person_who_does_not_answer_is_not_waited_for_twice() {
        let (out, _ended) = Out::new(std::io::sink());
        let asks = Asks { wait: Duration::from_millis(1), ..Asks::new(out, true) };
        let args = json!({});
        assert!(asks.has_a_person());
        assert_eq!(asks.ask(&question(&args)).await, None);
        assert!(!asks.has_a_person(), "the next question is refused at once");
        assert_eq!(asks.ask(&question(&args)).await, None);
    }

    #[test]
    fn the_agents_questions_become_one_form_and_its_answers_are_fitted() {
        let choice = |l: &str| Choice { label: l.into(), description: None };
        let one = Ask {
            header: "Store".into(),
            question: "Which store?".into(),
            options: vec![choice("SQLite"), choice("Files")],
            multi: false,
        };
        let many = Ask { multi: true, header: "Parts".into(), question: "Which parts?".into(), ..one.clone() };
        let asked = [one, many];
        let (message, fields) = fields(&asked);
        assert!(message.contains("1. Which store?") && message.contains("- SQLite"), "{message}");
        assert_eq!(fields["q1"]["enum"], json!(["SQLite", "Files"]));
        assert_eq!(fields["q2_1"]["type"], "boolean");
        let v = json!({"action": "accept", "content": {"q1": "Files", "q2_1": true, "q2_2": false, "q2_words": "and logs"}});
        let Reply::Answered(all) = replies(&asked, &v) else { panic!("answered") };
        assert_eq!((all[0].picked.clone(), all[1].picked.clone()), (vec!["Files".into()], vec!["SQLite".to_string()]));
        assert_eq!(all[1].text.as_deref(), Some("and logs"));
        assert_eq!(replies(&asked, &json!({"action": "decline"})), Reply::Skipped);
        assert_eq!(replies(&asked, &json!({"action": "accept", "content": {}})), Reply::Skipped);
    }
}
