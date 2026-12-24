//! What `/best`, `/upgrade` and `/test-strength` share: work the person starts by name, that asks them something now
//! and then and can be stopped, in the terminal chat and as commands of their own. Elsewhere they say where to run
//! them.

use std::future::Future;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Arc;

use ca_agent::policy::{Answer, Approver, Question};
use ca_agent::task::{Crew, Stop};
use ca_llm::money::Money;
use tokio::sync::{mpsc, oneshot};

use crate::app::App;
use crate::forge::visible;
use crate::session::{self, Opts, Prepared, Resume};
use crate::ui::Ui;
use crate::{best, test_strength, upgrade};

/// Said in the window and in an editor.
pub const ELSEWHERE: [(&str, &str); 3] = [
    (
        "/best",
        "Several tries at one task are made in a terminal: run code-arena chat in this folder and type /best N TASK there, or code-arena best N \"TASK\". Nothing was started.",
    ),
    (
        "/upgrade",
        "Dependencies are upgraded in a terminal: run code-arena chat in this folder and type /upgrade there, or code-arena upgrade. Nothing was started.",
    ),
    (
        "/test-strength",
        "The tests are tried in a terminal: run code-arena chat in this folder and type /test-strength there, or code-arena test-strength. Nothing was started.",
    ),
];

/// The same by the command's name.
pub fn elsewhere(name: &str) -> Option<&'static str> {
    ELSEWHERE.iter().find(|(n, _)| *n == name).map(|(_, said)| *said)
}

/// What the person asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Best(best::Asked),
    Upgrade(upgrade::Asked),
    Strength(test_strength::Asked),
}

/// The words of a line that is one of the three, and which: none when it is not, or when a command or a skill of the
/// person's or the project's has that name, which goes on being theirs.
pub fn is_ours<'a>(line: &'a str, sources: &[ca_agent::library::Source]) -> Option<(&'static str, &'a str)> {
    let line = line.trim();
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let name = ELSEWHERE.iter().map(|(n, _)| *n).find(|n| *n == word)?;
    let lib = ca_agent::library::load(sources);
    let theirs = |n: &str| lib.commands.iter().any(|c| c.name == n) || lib.skills.iter().any(|s| s.name == n);
    (!theirs(name.trim_start_matches('/'))).then_some((name, rest.trim()))
}

/// A line of [`is_ours`] read; how it is written, when it is not so.
pub fn read(name: &str, words: &str) -> Result<Work, String> {
    match name {
        "/best" => best::Asked::read(words).map(Work::Best),
        "/upgrade" => upgrade::Asked::read(words).map(Work::Upgrade),
        _ => test_strength::Asked::read(words).map(Work::Strength),
    }
}

/// The flags at the head of `words`, each given to `take` with what follows it; it says how many words it took (0:
/// it is no flag of the command's). What is left.
pub fn flags(words: &str, mut take: impl FnMut(&str, &str) -> Result<usize, String>) -> Result<&str, String> {
    let mut rest = words.trim();
    loop {
        let (word, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let after = after.trim_start();
        let next = after.split_whitespace().next().unwrap_or("");
        rest = match take(word, next)? {
            0 => return Ok(rest),
            1 => after,
            _ => after.strip_prefix(next).unwrap_or(after).trim_start(),
        };
        if rest.is_empty() {
            return Ok(rest);
        }
    }
}

/// How it ended: what is said, and the code a command of its own exits with.
#[derive(Debug, Default)]
pub struct Ended {
    pub said: String,
    pub code: i32,
}

impl Ended {
    pub fn ok(said: impl Into<String>) -> Ended {
        Ended { said: said.into(), code: 0 }
    }
    pub fn failed(said: impl Into<String>) -> Ended {
        Ended { said: said.into(), code: 1 }
    }
}

/// A question put to the person: a line they type answers it, none is no answer.
pub struct Put {
    pub text: String,
    pub answer: oneshot::Sender<Option<String>>,
}

/// Who answers.
#[derive(Clone)]
pub struct Person(Option<mpsc::UnboundedSender<Put>>);

impl Person {
    /// One whose questions come out of the receiver.
    pub fn there() -> (Person, mpsc::UnboundedReceiver<Put>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Person(Some(tx)), rx)
    }

    pub fn nobody() -> Person {
        Person(None)
    }

    pub fn is_there(&self) -> bool {
        self.0.is_some()
    }

    async fn line(&self, text: &str) -> Option<String> {
        let (answer, said) = oneshot::channel();
        self.0.as_ref()?.send(Put { text: text.into(), answer }).ok()?;
        said.await.ok().flatten()
    }

    /// Yes, by the whole word; no for a no, for nobody, and for an answer that never came.
    pub async fn yes(&self, question: &str) -> bool {
        let mut text = format!("{question} (yes or no)");
        loop {
            let Some(said) = self.line(&text).await else { return false };
            match said.trim().to_lowercase().as_str() {
                "yes" => return true,
                "no" | "n" => return false,
                _ => text = "Type yes or no.".into(),
            }
        }
    }

    /// One of the numbers; none for `none`, an empty line, nobody.
    pub async fn number(&self, question: &str, among: &[usize]) -> Option<usize> {
        let all = among.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        let mut text = format!("{question} ({all}, or none)");
        loop {
            let said = self.line(&text).await?;
            match said.trim().to_lowercase().as_str() {
                "" | "none" | "no" | "n" => return None,
                n => match n.parse().ok().filter(|n| among.contains(n)) {
                    Some(n) => return Some(n),
                    None => text = format!("Type one of {all}, or none."),
                },
            }
        }
    }
}

/// The permission questions of a command run in a terminal, asked as its own are.
struct Asks(Person);

#[async_trait::async_trait]
impl Approver for Asks {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let mut text = format!("{} {}", crate::chat::what_is_asked(q), q.subject);
        if let Some(why) = q.by().and_then(|_| crate::chat::why_shown(q)) {
            text.push_str(&format!("\n  {why}"));
        }
        if let Some(r) = q.risk {
            text.push_str(&format!("\n  {}", r.line()));
        }
        text.push_str(if q.always.is_some() { "\n  yes, no, or always" } else { "\n  yes or no" });
        loop {
            return match self.0.line(&text).await?.trim().to_lowercase().as_str() {
                "y" | "yes" => Some(Answer::Yes),
                "a" | "always" if q.always.is_some() => Some(Answer::Always),
                "n" | "no" => Some(Answer::No),
                _ => {
                    text = "Type yes or no.".into();
                    continue;
                }
            };
        }
    }

    fn has_a_person(&self) -> bool {
        self.0.is_there()
    }
}

/// What each of the three works with.
pub struct Desk<'a> {
    pub p: &'a mut Prepared,
    pub app: &'a App,
    pub ui: Ui,
    pub person: Person,
    pub stop: Arc<Stop>,
    /// What the person typed, as the session keeps it.
    pub line: String,
}

impl Desk<'_> {
    /// A step on the way, in small print. What a lock file, a check or a tool says may be in it, so nothing of it steers
    /// the terminal.
    pub fn tell(&self, text: &str) {
        self.ui.say(&self.ui.dim(&visible(text)));
    }

    /// The session as it is now, for work of its own.
    pub fn crew(&mut self) -> Result<Crew, String> {
        session::refresh_crew(self.p, self.ui);
        let crew = self.p.crew.lock().ok().and_then(|c| c.clone()).map(Crew::without_team);
        crew.ok_or_else(|| "It cannot start: the session is not set up for work of its own.".into())
    }

    /// Why no model may be asked now, when so.
    pub async fn no_model(&self) -> Option<String> {
        crate::projects::settled(self.p).await;
        if let Some(why) = crate::projects::refusal(self.p) {
            return Some(why);
        }
        let (gateway, model) = (&self.p.agent.gateway, &self.p.agent.model);
        if model.is_empty() {
            return Some("There is no model to ask: name one with -m, or see code-arena models.".into());
        }
        let providers = gateway.providers().map(|p| p.name.as_str());
        self.p.agent.apps.source(model, providers).map(|kind| {
            format!("{model} is {}'s own app, which has tools of its own: name another model for this.", kind.product())
        })
    }

    /// One limit in money for all of the work; it is lifted when what is given back goes.
    pub fn limit(&self, most: Option<Money>) -> Result<Limited, String> {
        let meter = self.p.agent.gateway.meter.clone();
        let Some(most) = most else { return Ok(Limited(None)) };
        if self.p.goals.get().prompt().is_some() {
            return Err("A goal is being worked on, whose limit in money is another: /goal pause first.".into());
        }
        if let Some(why) = crate::cost::refusal(self.p) {
            return Err(why);
        }
        meter.limit_goal(Some(most));
        Ok(Limited(Some(meter)))
    }

    /// What came of a change that went into the folder is kept as a turn of the session's.
    pub fn kept(&mut self, said: &str, tokens: &ca_llm::Usage, took: std::time::Duration) {
        ca_agent::worktree::apart::turn_ends(&mut self.p.agent, said);
        let model = self.p.agent.model.clone();
        let mut used = session::usage_kept(tokens, took, &model);
        session::keep_cost(self.p, &mut used);
        if let Ok(store) = self.p.store.lock() {
            let request = session::end_turn(&store, &self.p.session, session::Ended::Ok);
            session::keep_usage(&store, &self.p.session, request, &used);
        }
    }
}

/// A limit in money that holds while this lives.
pub struct Limited(Option<ca_llm::money::Meter>);

impl Drop for Limited {
    fn drop(&mut self) {
        if let Some(m) = &self.0 {
            m.rest_goal();
        }
    }
}

/// Does it, to its end.
pub async fn run(work: Work, desk: &mut Desk<'_>) -> Ended {
    let done = match work {
        Work::Best(asked) => best::run(asked, desk).await,
        Work::Upgrade(asked) => upgrade::run(asked, desk).await,
        Work::Strength(asked) => test_strength::run(asked, desk).await,
    };
    done.unwrap_or_else(Ended::failed)
}

/// How a command of its own is run.
pub struct Alone {
    pub opts: Opts,
    pub work: Work,
    pub line: String,
    /// Nobody is asked, though a terminal is there (`-p`).
    pub unattended: bool,
    pub json: bool,
}

/// As a command of its own (`code-arena best …`) or `-p "/best …"`: what comes of it on stdout, the rest on stderr.
pub async fn command(app: &mut App, a: Alone) -> anyhow::Result<i32> {
    let ui = app.ui;
    let asks = !a.unattended && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let (person, put) = if asks { Person::there() } else { (Person::nobody(), mpsc::unbounded_channel().1) };
    let approver: Arc<dyn Approver> = if asks { Arc::new(Asks(person.clone())) } else { Arc::new(ca_agent::NoAsking) };
    // What asks no model needs none, and waits for no server to say which there are.
    let without = match &a.work {
        Work::Best(_) => false,
        Work::Upgrade(u) => u.list,
        Work::Strength(_) => true,
    };
    let opts = Opts { interactive: false, modelless: without, kept_account: without, ..a.opts };
    let mut p = session::prepare(app, &opts, approver, Resume::New).await?;
    session::say_notices(&p.notices, ui);
    let stop: Arc<Stop> = Arc::default();
    let mut desk = Desk { p: &mut p, app, ui, person, stop: stop.clone(), line: a.line };
    let ended = attended(run(a.work, &mut desk), put, &stop, ui, typed).await?;
    if a.json {
        crate::run::print_body(&serde_json::json!({
            "result": ended.said, "is_error": ended.code != 0, "session": p.session, "exit_code": ended.code,
        }));
    } else {
        println!("{}", visible(ended.said.trim_end()));
    }
    if let Some(sync) = &p.sync {
        sync.flush(std::time::Duration::from_secs(5)).await;
    }
    crate::servers::close(&p.servers, std::time::Duration::from_secs(2)).await;
    Ok(ended.code)
}

/// A line typed in the terminal; none at its end (Ctrl+D, or it is gone).
fn typed() -> Option<String> {
    let mut line = String::new();
    matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0).then_some(line)
}

/// `work` to its end, its questions answered with lines of the terminal (`typed`); Ctrl+C asks it to stop, which it does in
/// order, and a second one ends it where it is.
async fn attended(
    work: impl Future<Output = Ended>,
    mut put: mpsc::UnboundedReceiver<Put>,
    stop: &Stop,
    ui: Ui,
    typed: fn() -> Option<String>,
) -> anyhow::Result<Ended> {
    let mut signals = crate::run::stop_signals()?;
    let (tx, mut lines) = mpsc::unbounded_channel::<Option<String>>();
    let mut waiting: Option<Put> = None;
    let mut reads = false;
    tokio::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Ok(done),
            Some(_) = signals.recv() => {
                if stop.asked() {
                    return Ok(Ended::failed("Stopped."));
                }
                ui.say("Stopping: what was made for it is taken away.");
                stop.ask();
                waiting = None;
            }
            Some(q) = put.recv() => {
                ui.say(&visible(&q.text));
                waiting = Some(q);
                if !reads {
                    reads = true;
                    let tx = tx.clone();
                    // A thread of its own: a read of the terminal cannot be taken back, and nothing waits for this one.
                    std::thread::spawn(move || {
                        loop {
                            let line = typed();
                            let end = line.is_none();
                            if tx.send(line).is_err() || end {
                                break;
                            }
                        }
                    });
                }
            }
            Some(line) = lines.recv() => {
                // The reader ended with that: the next question has another.
                reads &= line.is_some();
                if let Some(q) = waiting.take() {
                    let _ = q.answer.send(line);
                }
            }
        }
    }
}

/// Where the settings of the project at `cwd` have the person's own commands, to tell whether a line is ours.
pub fn sources(app: &App, cwd: Option<&Path>) -> Vec<ca_agent::library::Source> {
    let here = cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    match ca_workspace::Workspace::open(&here, &[]) {
        Ok(ws) => session::library_sources(app, ws.root()),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_come_before_the_words() {
        let mut seen = Vec::new();
        let left = flags("--all --cost 2 fix --all of it", |w, next| {
            Ok(match w {
                "--all" => {
                    seen.push(w.to_string());
                    1
                }
                "--cost" => {
                    seen.push(format!("{w}={next}"));
                    2
                }
                _ => 0,
            })
        });
        assert_eq!(left.as_deref(), Ok("fix --all of it"));
        assert_eq!(seen, ["--all", "--cost=2"]);
    }

    #[test]
    fn a_line_is_ours_by_its_whole_first_word() {
        assert_eq!(is_ours(" /best 2 fix it", &[]), Some(("/best", "2 fix it")));
        assert_eq!(is_ours("/upgrade", &[]), Some(("/upgrade", "")));
        assert_eq!(is_ours("/bestow it", &[]), None);
        // A command of the person's with that name goes on being theirs.
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir(d.path().join("commands")).expect("mkdir");
        std::fs::write(d.path().join("commands/best.md"), "Do your best.").expect("write");
        let theirs = ca_agent::library::Source { label: "mine".into(), dir: d.path().into() };
        assert_eq!(is_ours("/best 2 fix it", &[theirs]), None);
    }

    /// Answers the questions with these lines, in turn, and gives what was asked.
    async fn answers(mut put: mpsc::UnboundedReceiver<Put>, lines: &[Option<&str>]) -> Vec<String> {
        let mut asked = Vec::new();
        for l in lines {
            let Some(q) = put.recv().await else { break };
            asked.push(q.text);
            let _ = q.answer.send(l.map(str::to_string));
        }
        asked
    }

    /// Ctrl+D answers the question that stands; the one after it is asked and answered as any other.
    #[tokio::test]
    async fn the_end_of_the_terminals_input_is_no_answer_to_each_question() {
        let (p, put) = Person::there();
        let work = async move {
            let both = (p.yes("One?").await, p.yes("Two?").await);
            Ended::ok(format!("{both:?}"))
        };
        let said = Ui::capture();
        let stop = Stop::default();
        let done = attended(work, put, &stop, said.ui, || None);
        let done = tokio::time::timeout(std::time::Duration::from_secs(30), done).await.expect("it ends");
        assert_eq!(done.expect("ran").said, "(false, false)");
    }

    #[tokio::test]
    async fn only_the_whole_word_is_a_yes_and_no_answer_is_a_no() {
        assert!(!Person::nobody().yes("Go?").await);
        for (lines, is) in [(vec![Some("y"), Some(" YES ")], true), (vec![Some("no")], false), (vec![None], false)] {
            let (p, put) = Person::there();
            let (said, asked) = tokio::join!(p.yes("Go?"), answers(put, &lines));
            assert_eq!((said, asked.len()), (is, lines.len()));
        }
        let (p, put) = Person::there();
        let (said, asked) = tokio::join!(p.number("Which?", &[1, 3]), answers(put, &[Some("2"), Some("3")]));
        assert_eq!(said, Some(3));
        assert_eq!(asked, ["Which? (1, 3, or none)", "Type one of 1, 3, or none."]);
        let (p, put) = Person::there();
        assert_eq!(tokio::join!(p.number("Which?", &[1]), answers(put, &[Some("")])).0, None);
    }
}
