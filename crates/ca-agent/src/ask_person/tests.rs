use super::*;
use crate::goal::{Budget, Goal};
use crate::policy::{Answer, NoAsking, Question};
use std::sync::Mutex;
use std::time::Duration;

fn q(options: Value) -> Value {
    json!({"questions": [{"header": "Store", "question": "Which store?", "options": options}]})
}

fn picked(labels: &[&str], text: Option<&str>) -> Said {
    Said { picked: labels.iter().map(|s| s.to_string()).collect(), text: text.map(str::to_string) }
}

fn ctx() -> (tempfile::TempDir, Context) {
    let d = tempfile::tempdir().expect("temp");
    let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
    (d, Context::new(Arc::new(ws), None, Duration::from_secs(5)))
}

fn tool(approver: Arc<dyn Approver>, goals: Arc<GoalBook>) -> AskPerson {
    AskPerson { approver, goals, hooks: Arc::default() }
}

#[test]
fn what_can_be_mended_safely_is_and_the_rest_is_told_what_to_change() {
    let ok = read(&q(json!(["SQLite", {"label": "Postgres", "description": "a server"}, "Other…"]))).expect("mended");
    let labels: Vec<&str> = ok[0].options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["SQLite", "Postgres"], "bare options are taken, an Other is always allowed anyway");
    assert_eq!((ok[0].multi, ok[0].options[1].description.as_deref()), (false, Some("a server")));
    // One question given bare, or the list as a string.
    let bare = json!({"questions": {"question": "Which?", "options": ["a", "b", "a"], "multi": true}});
    let ok = read(&bare).expect("one");
    assert_eq!((ok[0].header.as_str(), ok[0].options.len(), ok[0].multi), ("Question", 2, true));
    assert!(read(&json!({"questions": r#"[{"question": "Which?", "options": ["a", "b"]}]"#})).is_ok());
    let long = json!({"questions": [{"header": "A very long header indeed", "question": "?", "options": ["a", "b"]}]});
    assert_eq!(read(&long).expect("cut")[0].header, "A very long hea…");

    let why = |v: Value| read(&v).expect_err("refused");
    assert!(why(q(json!([]))).contains("needs 2 to 4 different options"));
    assert!(why(q(json!(["only", "only"]))).contains("needs 2 to 4"), "the same option twice is one");
    assert!(why(q(json!(["a", "b", "c", "d", "e"]))).contains("5 options are too many"));
    assert!(why(q(json!(["a", {"label": "A", "description": "another"}]))).contains("tell them apart"));
    assert!(why(q(json!(["a", "x".repeat(101)]))).contains("over 100 characters"));
    assert!(why(json!({"questions": []})).contains("is empty"));
    assert!(why(json!({"questions": 3})).contains("must be a list"));
    let five = vec![json!({"question": "?", "options": ["a", "b"]}); 5];
    assert!(why(json!({"questions": five})).contains("5 questions are too many"));
    let text = json!({"questions": [{"question": "y".repeat(601), "options": ["a", "b"]}]});
    assert!(why(text).starts_with("Question 1: its text is over 600"));
}

#[test]
fn control_characters_never_reach_a_terminal() {
    let sneaky = json!({"questions": [{"header": "\u{1b}[2J", "question": "Which\u{7}\r\none?\u{202e}",
        "options": [{"label": "a\u{1b}]0;x\u{9c}", "description": "d\u{0}e"}, "b"]}]});
    let all = read(&sneaky).expect("cleaned");
    let shown = serde_json::to_string(&all).expect("json");
    assert!(!shown.contains("\\u00") && !shown.contains('\u{202e}') && !shown.contains('\u{9c}'), "{shown}");
    assert_eq!(all[0].question, "Which one?");
    // Nor what turns the direction of the text after it, or cannot be seen: two labels would look the same.
    let odd = read(&q(json!(["a\u{2067}b\u{2069}", "c\u{feff}", "می\u{200c}خواهم"]))).expect("cleaned");
    let labels: Vec<&str> = odd[0].options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["a b", "c", "می\u{200c}خواهم"], "the joiners that words are written with stay");
    assert!(read(&q(json!(["yes", "yes\u{200b}"]))).is_err(), "one option, twice");
    let Reply::Answered(said) = fitted(&all, &[picked(&[], Some("two\u{1b}[1m\r\nlines"))]) else { panic!("answered") };
    assert_eq!(said[0].text.as_deref(), Some("two [1m\nlines"));
}

#[test]
fn an_answer_is_fitted_to_what_was_asked_and_nothing_said_is_a_skip() {
    let one = read(&q(json!(["a", "b", "c"]))).expect("read");
    let many = vec![Ask { multi: true, ..one[0].clone() }, one[0].clone()];
    assert_eq!(fitted(&one, &[picked(&["c", "a"], None)]), Reply::Answered(vec![picked(&["a"], None)]), "one only");
    assert_eq!(
        fitted(&many, &[picked(&["c", "a", "nope"], Some(" and so "))]),
        Reply::Answered(vec![picked(&["a", "c"], Some("and so")), Said::default()]),
        "only what was offered, and an entry for each question"
    );
    assert_eq!(fitted(&one, &[picked(&["nope"], Some("  "))]), Reply::Skipped);
    assert_eq!(fitted(&one, &[]), Reply::Skipped);
    let text = result(&many, &Reply::Answered(vec![picked(&["a", "c"], Some("and so")), Said::default()]));
    assert_eq!(
        text,
        "The person answered.\nQ: Which store?\nA: a, c; in their own words: and so\nQ: Which store?\nA: (no answer: choose what fits best and say what you assumed)"
    );
}

/// Says what it is told to, once it is asked; nothing to say: it waits, and keeps why it was taken back.
struct Person {
    says: Option<Reply>,
    asked: tokio::sync::Notify,
    back: Mutex<Option<String>>,
}

impl Person {
    fn new(says: Option<Reply>) -> Arc<Person> {
        Arc::new(Person { says, asked: Default::default(), back: Default::default() })
    }
}

struct Back<'a>(&'a Person, &'a OnceLock<String>);
impl Drop for Back<'_> {
    fn drop(&mut self) {
        *self.0.back.lock().expect("lock") = self.1.get().cloned();
    }
}

#[async_trait::async_trait]
impl Approver for Person {
    async fn ask(&self, _q: &Question<'_>) -> Option<Answer> {
        None
    }
    async fn question(&self, q: &Asking<'_>) -> Reply {
        let _back = Back(self, q.withdrawn);
        self.asked.notify_one();
        match &self.says {
            Some(r) => r.clone(),
            None => std::future::pending().await,
        }
    }
}

#[tokio::test]
async fn the_answers_are_given_in_words_and_a_skip_or_nobody_says_to_choose() {
    let (_d, ctx) = ctx();
    let args = q(json!(["SQLite", "Postgres"]));
    let ask = |r: Reply| tool(Person::new(Some(r)), Arc::default());
    let o = ask(Reply::Answered(vec![picked(&["SQLite"], None)])).run(args.clone(), &ctx).await;
    assert_eq!((o.is_error, o.text.as_str()), (false, "The person answered.\nQ: Which store?\nA: SQLite"));
    assert_eq!(ask(Reply::Skipped).run(args.clone(), &ctx).await.text, SKIPPED);
    // An approver that knows no questions answers that nobody can be asked.
    let o = tool(Arc::new(NoAsking), Arc::default()).run(args.clone(), &ctx).await;
    assert_eq!((o.is_error, o.text.as_str()), (false, NOBODY));
    assert!(ask(Reply::Skipped).run(json!({"questions": []}), &ctx).await.is_error);
    assert_eq!(ask(Reply::Skipped).subject(&args), "Which store?");
}

#[tokio::test]
async fn while_a_goal_is_worked_on_nobody_is_asked_and_one_started_meanwhile_takes_the_question_back() {
    let (_d, ctx) = ctx();
    let args = q(json!(["SQLite", "Postgres"]));
    let goals = Arc::new(GoalBook::default());
    let person = Person::new(None);
    let t = tool(person.clone(), goals.clone());
    let start = async {
        person.asked.notified().await;
        // A change that starts no goal leaves the question waiting.
        goals.change(|_| ());
        goals.change(|g| g.set(Goal::new("ship it", None, Budget::default()))).expect("set");
    };
    let (o, ()) = tokio::join!(t.run(args.clone(), &ctx), start);
    assert_eq!(o.text, GOAL);
    assert_eq!(person.back.lock().expect("lock").as_deref(), Some(WITHDRAWN));
    // On from the start: answered at once, the person never asked.
    *person.back.lock().expect("lock") = Some("untouched".into());
    assert_eq!(t.run(args, &ctx).await.text, GOAL);
    assert_eq!(person.back.lock().expect("lock").as_deref(), Some("untouched"));
}
