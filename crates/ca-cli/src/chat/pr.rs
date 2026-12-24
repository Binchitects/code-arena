//! `/pr` in this terminal: reads the branch, asks the remote and has the model write the text, then puts the one
//! question, which is answered on a line of its own: `yes`, `no`, or a word that changes the title, the body or
//! whether it is a draft (and the question is shown again as it then stands). Only a `yes` typed there sends
//! anything. Ctrl+C stops what runs, and answers the question with no.

use crossterm::event::{Event, KeyEventKind};
use tokio::sync::mpsc;

use super::editor::{Action, Editor};
use super::{Drawn, Keys, Working, draw, finish_prompt};
use crate::app::App;
use crate::forge::run::Stop;
use crate::pull_request::{Asked, Found, No, Place, Proposal, Writer, compose};
use crate::session::Prepared;
use crate::ui::{self, Ui};

const HOW_ENTRY: &str =
    " changelog writes the entry and leaves this for later; no changelog asks for none in this session.";
const HOW: &str =
    "yes opens it, no leaves it. title or body changes that text (title NEW WORDS), draft or ready how it is opened.";

/// Runs it to its end, saying each step.
pub(super) async fn run(
    words: &str,
    p: &mut Prepared,
    app: &App,
    ui: Ui,
    keys: &mut Keys<'_>,
    mut working: Working<'_>,
) {
    let asked = match Asked::read(words) {
        Ok(a) => a,
        Err(how) => return ui.say(&how),
    };
    let stop = Stop::default();
    let place = Place {
        dir: p.agent.ctx.workspace.cwd().to_path_buf(),
        data: app.paths.data.clone(),
        root: p.agent.ctx.workspace.root().to_path_buf(),
        forges: app.settings.value(&ca_settings::schema::FORGES),
        path: crate::pull_request::search_path(),
        window: false,
        stop: stop.clone(),
    };
    let writer =
        Writer { gateway: p.agent.gateway.clone(), model: p.agent.model.clone(), window: p.agent.window.clone() };
    ui.say(&ui.dim("Reading the branch and asking its remote; the model writes the text. Ctrl+C stops it."));
    let made = keys
        .while_working(prepared(place.clone(), asked, writer, crate::commit::entry_wanted(&p.session)), working.again())
        .await;
    let mut proposal = match made {
        Some(Ok(p)) => p,
        Some(Err(no)) => return ui.say(&ui.yellow(&no.said())),
        None => {
            stop.ask();
            return ui.say(&ui.yellow(&No::Stopped.said()));
        }
    };
    let (offered, answer) = (proposal.entry.is_some(), ask(ui, keys.keys, &mut proposal).await);
    if offered && (proposal.entry.is_none() || answer == Answer::No) {
        crate::commit::want_entry(&p.session, false);
    }
    match answer {
        Answer::Yes => {}
        Answer::No => return ui.say("Not opened: nothing was sent."),
        Answer::Entry => {
            let said = tokio::task::spawn_blocking(move || place.add_entry(&proposal)).await;
            return ui.say(&format!("{} Nothing was sent.", said.unwrap_or_default()));
        }
    }
    ui.say(&ui.dim("Sending the branch, then opening it. Ctrl+C stops it."));
    let mut opening = tokio::task::spawn_blocking(move || place.open(&proposal));
    let done = match keys.while_working(&mut opening, working).await {
        Some(done) => done,
        None => {
            stop.ask();
            // How far it came is for it to say.
            opening.await
        }
    };
    match done {
        Ok(Ok((_, said))) => ui.say(&said),
        Ok(Err(no)) => ui.say(&ui.red(&no.said())),
        Err(e) => ui.say(&ui.red(&format!("It ended unexpectedly: {e}"))),
    }
}

/// All that comes before the question.
async fn prepared(place: Place, asked: Asked, writer: Writer, entry: bool) -> Result<Proposal, No> {
    let ready = asked.ready;
    let read = tokio::task::spawn_blocking(move || match place.facts(&asked)? {
        Found::Open(said) => Err(No::Said(said)),
        Found::Ready(f) => place.material(&f).map(|m| (*f, m)),
    });
    let (facts, mut material) = read.await.map_err(|e| No::Said(format!("It ended unexpectedly: {e}")))??;
    material.changelog = material.changelog.filter(|_| entry);
    Ok(compose(Some(writer), facts, &material, ready).await)
}

/// What a line typed at the question does.
#[derive(Debug, PartialEq)]
enum Said {
    Yes,
    No,
    Title(String),
    Body(String),
    Draft(bool),
    /// The changelog's entry: written there, or left out.
    Entry(bool),
    /// None of them: how to answer is said again.
    Other,
}

fn read(line: &str) -> Said {
    let line = line.trim();
    match line.to_lowercase().as_str() {
        "changelog" => return Said::Entry(true),
        "no changelog" => return Said::Entry(false),
        _ => {}
    }
    let (word, rest) = line.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
    match (word.to_lowercase().as_str(), rest.is_empty()) {
        // The whole word: a `y` may be meant for a permission question that came between (a background sub-agent's).
        ("yes", true) => Said::Yes,
        ("n" | "no", true) => Said::No,
        ("draft", true) => Said::Draft(true),
        ("ready", true) => Said::Draft(false),
        ("title", _) => Said::Title(rest.to_string()),
        ("body", _) => Said::Body(rest.to_string()),
        _ => Said::Other,
    }
}

/// How the question was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    /// The changelog's entry is to be written, and nothing sent.
    Entry,
}

/// Puts the question until it is answered.
async fn ask(ui: Ui, keys: &mut mpsc::UnboundedReceiver<Event>, p: &mut Proposal) -> Answer {
    ui::out("\x07");
    loop {
        let how = format!("{HOW}{}", if p.entry.is_some() { HOW_ENTRY } else { "" });
        ui.say(&format!("{}\n{}", p.words(), ui.dim(&how)));
        let said = loop {
            match line(keys, "").await.as_deref().map(read) {
                None => return Answer::No,
                Some(Said::Other) => ui.say(&ui.dim(&how)),
                Some(s) => break s,
            }
        };
        let changed = match said {
            Said::Yes => return Answer::Yes,
            Said::No | Said::Other => return Answer::No,
            Said::Entry(true) if p.entry.is_some() => return Answer::Entry,
            Said::Entry(true) => Err("There is no entry for a changelog here.".into()),
            Said::Entry(false) => {
                p.entry = None;
                Ok(())
            }
            Said::Draft(on) => {
                p.draft = on;
                Ok(())
            }
            // The word alone: the text as it is, to be changed on the line. Ctrl+C there leaves it as it was.
            Said::Title(t) if t.is_empty() => match line(keys, &p.text.title).await {
                Some(t) => p.change(Some(&t), None),
                None => Ok(()),
            },
            Said::Title(t) => p.change(Some(&t), None),
            Said::Body(t) if t.is_empty() => match line(keys, &p.text.body).await {
                Some(t) => p.change(None, Some(&t)),
                None => Ok(()),
            },
            Said::Body(t) => p.change(None, Some(&t)),
        };
        if let Err(why) = changed {
            ui.say(&ui.yellow(&why));
        }
    }
}

/// One line typed, begun with `text` (none: Ctrl+C on an empty line, Ctrl+D, or the terminal is gone).
pub(super) async fn line(keys: &mut mpsc::UnboundedReceiver<Event>, text: &str) -> Option<String> {
    let (mut ed, mut drawn) = (Editor::default(), Drawn::default());
    ed.set(text);
    draw(&ed, &mut drawn);
    loop {
        let done = match keys.recv().await {
            None => return None,
            Some(Event::Paste(t)) => {
                ed.paste(&t);
                None
            }
            Some(Event::Key(k)) if k.kind == KeyEventKind::Press => match ed.key(k) {
                Action::Submit(line) => Some(Some(line)),
                Action::Interrupt | Action::Exit => Some(None),
                _ => None,
            },
            Some(_) => None,
        };
        match done {
            None => draw(&ed, &mut drawn),
            Some(done) => {
                finish_prompt(&ed.text(), &mut drawn);
                return done;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    #[test]
    fn only_a_yes_is_a_yes() {
        assert_eq!(read(" Yes "), Said::Yes);
        // The letter alone answers the permission questions, one of which (a background sub-agent's) may come between.
        for other in ["y", "yes please", "ok", "sure", "/pr yes", "1"] {
            assert_eq!(read(other), Said::Other, "{other}");
        }
        assert_eq!(read("no"), Said::No);
        assert_eq!(read("title fix: the parser"), Said::Title("fix: the parser".into()));
        assert_eq!((read("body"), read("ready")), (Said::Body(String::new()), Said::Draft(false)));
    }

    fn typed(tx: &mpsc::UnboundedSender<Event>, text: &str) {
        for c in text.chars() {
            tx.send(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))).expect("key");
        }
        tx.send(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))).expect("enter");
    }

    fn ctrl_c(tx: &mpsc::UnboundedSender<Event>) {
        tx.send(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))).expect("key");
    }

    #[tokio::test]
    async fn the_title_and_the_body_are_changed_and_the_question_comes_again() {
        let (capture, (tx, mut keys)) = (Ui::capture(), mpsc::unbounded_channel());
        let mut p = Proposal::sample();
        for l in ["what?", "title fix: mine", "title", "body Said so.", "ready", "yes"] {
            // `title` alone puts the title there on the line: more is typed after it.
            typed(&tx, l);
            if l == "title" {
                typed(&tx, " too");
            }
        }
        assert_eq!(ask(capture.ui, &mut keys, &mut p).await, Answer::Yes);
        assert_eq!((p.text.title.as_str(), p.text.body.as_str(), p.draft), ("fix: mine too", "Said so.", false));
        let shown = capture.lines().join("\n");
        assert!(shown.contains("Open this draft pull request?") && shown.contains("Title: fix: mine too"), "{shown}");
        assert!(shown.contains("Open this pull request?"), "{shown}");
    }

    #[tokio::test]
    async fn ctrl_c_a_no_and_a_terminal_gone_are_no() {
        for how in 0..3 {
            let (capture, (tx, mut keys)) = (Ui::capture(), mpsc::unbounded_channel());
            match how {
                0 => ctrl_c(&tx),
                1 => typed(&tx, "no"),
                _ => drop(tx),
            }
            assert_eq!(ask(capture.ui, &mut keys, &mut Proposal::sample()).await, Answer::No, "{how}");
        }
        // While a title is changed, it leaves the title as it was and the question open.
        let (capture, (tx, mut keys)) = (Ui::capture(), mpsc::unbounded_channel());
        let mut p = Proposal::sample();
        typed(&tx, "title");
        // The first clears the line, the second leaves it.
        ctrl_c(&tx);
        ctrl_c(&tx);
        typed(&tx, "yes");
        assert_eq!(ask(capture.ui, &mut keys, &mut p).await, Answer::Yes);
        assert_eq!(p.text.title, Proposal::sample().text.title);
    }

    #[tokio::test]
    async fn the_changelogs_entry_is_written_or_left_out_by_its_own_word() {
        let log = ca_agent::changelog::Log::of("CHANGELOG.md", "## Unreleased\n\n- A list.\n", &[]).expect("log");
        let entry = ca_agent::changelog::Entry { section: String::new(), text: "A search.".into() };
        let with = || Proposal { entry: Some((log.clone(), entry.clone())), ..Proposal::sample() };
        let (capture, (tx, mut keys)) = (Ui::capture(), mpsc::unbounded_channel());
        typed(&tx, "changelog");
        assert_eq!(ask(capture.ui, &mut keys, &mut with()).await, Answer::Entry);
        assert!(capture.lines().join("\n").contains("no changelog asks for none"));
        let mut p = with();
        typed(&tx, "no changelog");
        typed(&tx, "changelog");
        typed(&tx, "yes");
        assert_eq!(ask(capture.ui, &mut keys, &mut p).await, Answer::Yes);
        assert_eq!(p.entry, None);
    }
}
