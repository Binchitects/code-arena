//! The agent's own questions (`ask_person`) in the terminal: each printed with its options numbered, answered on a
//! line of its own with numbers or the person's words; an empty line leaves it to the agent. The line is edited as the
//! prompt is, apart from what the person was typing for the model: that is kept, and goes on once this is answered.

use std::sync::{Arc, Mutex};

use ca_agent::ask_person::{Ask, Asking, Reply, Said, fitted};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::oneshot;

use super::editor::{Action, Editor};
use super::{Drawn, draw, finish_prompt};
use crate::ui::{self, Ui};

/// The questions the turn waits on, when it does.
pub(super) type Asked = Arc<Mutex<Option<Waiting>>>;

pub(super) struct Waiting {
    ui: Ui,
    questions: Vec<Ask>,
    /// What was said to the first of them; the next is the one shown.
    said: Vec<Said>,
    line: Editor,
    drawn: Drawn,
    tx: oneshot::Sender<Reply>,
}

/// Asks, and waits for as long as the person takes. One at a time: the caller holds what makes it so.
pub(super) async fn ask(ui: Ui, asked: &Asked, q: &Asking<'_>) -> Reply {
    let (tx, rx) = oneshot::channel();
    let _let_go = LetGo { ui, asked, q: *q };
    if let Ok(mut slot) = asked.lock() {
        let mut w = Waiting {
            ui,
            questions: q.questions.to_vec(),
            said: Vec::new(),
            line: Editor::default(),
            drawn: Drawn::default(),
            tx,
        };
        ui::out("\x07");
        w.show();
        *slot = Some(w);
    }
    rx.await.unwrap_or(Reply::Skipped)
}

/// Questions let go unanswered (the turn stopped, a goal was started): the keys are the rest's again, and the person is
/// told why when there is a why.
struct LetGo<'a> {
    ui: Ui,
    asked: &'a Asked,
    q: Asking<'a>,
}

impl Drop for LetGo<'_> {
    fn drop(&mut self) {
        let Some(mut w) = self.asked.lock().ok().and_then(|mut a| a.take()) else { return };
        finish_prompt(&w.line.text(), &mut w.drawn);
        if let Some(why) = self.q.withdrawn.get() {
            ui::out(&format!("{}\n", self.ui.yellow(&format!("not asked any more: {why}"))));
        }
    }
}

impl Waiting {
    /// The question that waits, printed with its options, and the line to answer it on.
    fn show(&mut self) {
        let at = self.said.len();
        ui::out(&format!("{}\n", said_question(self.ui, &self.questions[at], at + 1, self.questions.len())));
        draw(&self.line, &mut self.drawn);
    }

    /// The line sent as the answer: true once every question has its own.
    fn answer(&mut self, line: &str) -> bool {
        finish_prompt(line, &mut self.drawn);
        match read(&self.questions[self.said.len()], line) {
            Err(why) => {
                ui::out(&format!("  {}\n", self.ui.yellow(&why)));
                draw(&self.line, &mut self.drawn);
                return false;
            }
            Ok(said) => {
                let words = if said == Said::default() { "left to the agent".into() } else { said.picked.join(", ") };
                if !words.is_empty() {
                    ui::out(&format!("  {}\n", self.ui.dim(&words)));
                }
                self.said.push(said);
            }
        }
        if self.said.len() == self.questions.len() {
            return true;
        }
        self.show();
        false
    }
}

/// A key (or a paste) while a question waits: typed on its line. False when none waits, and for the keys that are the
/// turn's all the same (Ctrl+C stops it, Shift+Tab changes the mode).
pub(super) fn takes(asked: &Asked, ev: &Event) -> bool {
    let Ok(mut slot) = asked.lock() else { return false };
    let Some(w) = slot.as_mut() else { return false };
    let sent = match ev {
        Event::Paste(text) => {
            w.line.paste(text);
            None
        }
        Event::Key(k) if k.kind == KeyEventKind::Press => {
            let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
            if k.code == KeyCode::BackTab || ctrl && k.code == KeyCode::Char('c') {
                return false;
            }
            // Enter on an empty line does nothing in the prompt; here it skips.
            let empty = w.line.text().trim().is_empty();
            match w.line.key(*k) {
                Action::Submit(line) => Some(line),
                _ if empty && k.code == KeyCode::Enter && w.line.text().is_empty() => Some(String::new()),
                _ => None,
            }
        }
        Event::Resize(..) => None,
        _ => return true,
    };
    match sent {
        None => draw(&w.line, &mut w.drawn),
        Some(line) => {
            if w.answer(&line)
                && let Some(w) = slot.take()
            {
                let _ = w.tx.send(fitted(&w.questions, &w.said));
            }
        }
    }
    true
}

/// Something else is said while a question waits (the mode changed): under its line, which is drawn again after.
pub(super) struct Aside<'a>(&'a Asked);

pub(super) fn aside(asked: &Asked) -> Aside<'_> {
    if let Ok(mut slot) = asked.lock()
        && let Some(w) = slot.as_mut()
    {
        finish_prompt(&w.line.text(), &mut w.drawn);
    }
    Aside(asked)
}

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(w) = slot.as_mut()
        {
            draw(&w.line, &mut w.drawn);
        }
    }
}

/// A question as the terminal prints it.
fn said_question(ui: Ui, q: &Ask, at: usize, of: usize) -> String {
    let mut out = format!("{} {}", ui.accent(&format!("{}:", q.header)), ui.bold(&q.question));
    if of > 1 {
        out.push_str(&ui.dim(&format!(" ({at} of {of})")));
    }
    for (i, o) in q.options.iter().enumerate() {
        out.push_str(&format!("\n  {} {}", ui.bold(&format!("{}.", i + 1)), o.label));
        if let Some(d) = &o.description {
            out.push_str(&format!("  {}", ui.dim(d)));
        }
    }
    let how = if q.multi { "One or more numbers (1,2)" } else { "A number" };
    out.push_str(&format!("\n  {}", ui.dim(&format!("{how}, or your own words. Enter alone leaves it to the agent."))));
    out
}

/// What a line answers: the numbers of options (several where that is allowed), a label as it is written, else the
/// person's own words; nothing: left to the agent. `Err` says what to type instead. The numbers come first: an option
/// labelled "2" may stand under another number, and the number is what the person is told to type.
fn read(q: &Ask, line: &str) -> Result<Said, String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(Said::default());
    }
    let numbers = numbered(q, line);
    if let Some(Ok(said)) = numbers {
        return Ok(said);
    }
    if let Some(o) = q.options.iter().find(|o| o.label.to_lowercase() == line.to_lowercase()) {
        return Ok(Said { picked: vec![o.label.clone()], text: None });
    }
    numbers.unwrap_or_else(|| Ok(Said { picked: vec![], text: Some(line.to_string()) }))
}

/// The options a line of numbers picks, or what is wrong with them. None when it is not one: each is one digit, as a
/// larger number (a port, a year) is an answer in the person's own words.
fn numbered(q: &Ask, line: &str) -> Option<Result<Said, String>> {
    let parts: Vec<&str> = line.split([',', ' ']).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || !parts.iter().all(|p| p.len() == 1 && p.as_bytes()[0].is_ascii_digit()) {
        return None;
    }
    let mut picked: Vec<usize> = Vec::new();
    for p in &parts {
        let n = usize::from(p.as_bytes()[0] - b'0');
        if n == 0 || n > q.options.len() {
            return Some(Err(format!("There is no option {n}: type 1 to {}, or your own words.", q.options.len())));
        }
        if !picked.contains(&(n - 1)) {
            picked.push(n - 1);
        }
    }
    if picked.len() > 1 && !q.multi {
        return Some(Err("Only one can be picked: type its number, or your own words.".into()));
    }
    picked.sort_unstable();
    Some(Ok(Said { picked: picked.into_iter().map(|i| q.options[i].label.clone()).collect(), text: None }))
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use crossterm::event::KeyEvent;
    use serde_json::json;

    use super::*;
    use ca_agent::ask_person::Choice;

    fn asks() -> Vec<Ask> {
        ca_agent::ask_person::read(&json!({"questions": [
            {"header": "Store", "question": "Which store?", "options": ["SQLite", {"label": "Postgres", "description": "a server"}]},
            {"header": "Parts", "question": "Which parts?", "options": ["a", "b", "c"], "multi": true}
        ]}))
        .expect("questions")
    }

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn types(asked: &Asked, line: &str) {
        for c in line.chars() {
            assert!(takes(asked, &press(KeyCode::Char(c))), "{c} is the question's");
        }
        assert!(takes(asked, &press(KeyCode::Enter)));
    }

    #[test]
    fn a_line_is_read_as_numbers_as_a_label_or_as_words() {
        let all = asks();
        let (one, many) = (&all[0], &all[1]);
        let picked = |l: &[&str]| Ok(Said { picked: l.iter().map(|s| s.to_string()).collect(), text: None });
        let words = |t: &str| Ok(Said { picked: vec![], text: Some(t.into()) });
        assert_eq!(read(one, " 2 "), picked(&["Postgres"]));
        assert_eq!(read(one, "sqlite"), picked(&["SQLite"]));
        assert_eq!(read(many, "3, 1 3"), picked(&["a", "c"]));
        assert_eq!(read(one, "5432"), words("5432"), "a number that is no option's is words");
        assert_eq!(read(one, "2 weeks from now"), words("2 weeks from now"));
        assert_eq!(read(one, "DuckDB"), words("DuckDB"));
        assert_eq!(read(one, ","), words(","));
        assert_eq!(read(one, "  "), Ok(Said::default()));
        // Labels that are numbers: the number before an option is what is typed, and a label that is no option's number
        // is still taken as the label.
        let sizes =
            Ask { options: ["2", "4"].map(|l| Choice { label: l.into(), description: None }).into(), ..one.clone() };
        assert_eq!(read(&sizes, "2"), picked(&["4"]), "the second option, as it is numbered");
        assert_eq!(read(&sizes, "4"), picked(&["4"]));
        assert!(read(one, "3").expect_err("none").contains("no option 3: type 1 to 2"));
        assert!(read(one, "1 2").expect_err("one").contains("Only one"));
    }

    #[test]
    fn a_question_is_printed_with_its_options_numbered_and_how_to_answer() {
        let capture = Ui::capture();
        let all = asks();
        assert_eq!(
            said_question(capture.ui, &all[0], 1, 1),
            "Store: Which store?\n  1. SQLite\n  2. Postgres  a server\n  A number, or your own words. Enter alone leaves it to the agent."
        );
        let many = said_question(capture.ui, &all[1], 2, 2);
        assert!(many.starts_with("Parts: Which parts? (2 of 2)\n") && many.contains("One or more numbers"), "{many}");
    }

    #[tokio::test]
    async fn the_keys_answer_each_question_in_turn_and_a_wrong_number_asks_again() {
        let (capture, asked, questions, withdrawn) = (Ui::capture(), Asked::default(), asks(), OnceLock::new());
        assert!(!takes(&asked, &press(KeyCode::Char('1'))), "none waits: the key is the rest's");
        let q = Asking { questions: &questions, withdrawn: &withdrawn };
        let person = async {
            types(&asked, "7");
            types(&asked, "2");
            let ctrl_c = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
            assert!(!takes(&asked, &ctrl_c), "Ctrl+C is the turn's");
            assert!(!takes(&asked, &Event::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))));
            assert!(takes(&asked, &Event::Paste("only the\r\nparsar".into())), "a paste goes to the line, unsent");
            assert!(takes(&asked, &press(KeyCode::Backspace)));
            assert!(takes(&asked, &press(KeyCode::Backspace)));
            types(&asked, "er");
        };
        let (reply, ()) = tokio::join!(ask(capture.ui, &asked, &q), person);
        assert_eq!(
            reply,
            Reply::Answered(vec![
                Said { picked: vec!["Postgres".into()], text: None },
                Said { picked: vec![], text: Some("only the\nparser".into()) }
            ])
        );
        assert!(asked.lock().expect("lock").is_none());
        // An empty line for each: skipped.
        let skips = async {
            types(&asked, "");
            types(&asked, "  ");
        };
        assert_eq!(tokio::join!(ask(capture.ui, &asked, &q), skips).0, Reply::Skipped);
    }

    #[tokio::test]
    async fn a_question_let_go_gives_the_keys_back() {
        let (capture, asked, questions, withdrawn) = (Ui::capture(), Asked::default(), asks(), OnceLock::new());
        let q = Asking { questions: &questions, withdrawn: &withdrawn };
        {
            let asking = ask(capture.ui, &asked, &q);
            tokio::pin!(asking);
            assert!(futures_util::poll!(&mut asking).is_pending());
            assert!(takes(&asked, &press(KeyCode::Char('x'))));
        }
        assert!(!takes(&asked, &press(KeyCode::Char('x'))));
    }
}
