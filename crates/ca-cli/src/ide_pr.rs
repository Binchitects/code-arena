//! `/pr` in the driver: a pull request opened from the window or the page (`crate::pull_request` does it).
//!
//! - `pr_start{words?, base?, ready?, remote?, repo?}` [T]: reads the branch, asks its remote and has the model write
//!   the text. `words` are those typed after `/pr`; the fields say the same. `repo` is the repository's folder as the
//!   `git_` messages name it (left out: the project's own). One is worked on at a time: asked again while one is read
//!   or sent, the faces are told where that is; while its question waits, the new one takes its place.
//! - `pr_answer{id?, yes: true|false, title?, body?}` [T]: the person's answer to the question that waits, with the
//!   title and body as they changed them. With no `yes` (`pr_answer{title}`, `/pr title WORDS`) only the text
//!   changes, and the question is said again. An answer to another `id` changes nothing.
//!   `pr_answer{changelog: true}` (`/pr changelog`) writes the entry that was shown into the changelog and ends the
//!   question, nothing sent; `changelog: false` leaves it out and asks again, and none is offered in the session.
//! - `pr_stop{}` [T]: stops what runs; while the question waits it is a no.
//! - `pr{id, state, …}`, to every face, and in `state` (`pr`) while one is worked on: `preparing`;
//!   `question{proposal}`, which [`Proposal::card`] fills; `opening`; then its end: `opened{url, number, said}`,
//!   `failed{error, kind?}` (`kind: "not_trusted"`: the folder must be trusted first) or `closed{said}`.
//!
//! The question and the end are also a `notice`. The question's carries `card: "pr"`: a face that shows the card
//! passes it over, and one that does not know of either shows its words, which say how to answer by typing.
//!
//! Nothing is sent before a `yes`, in no mode of the session, and nothing but a face says one: the model has no tool
//! that reaches this, and a loop or a sub-agent has no way to it.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::forge::run::Stop;
use crate::ide_ext::{Area, Rule, Shared, kind, say, send};
use crate::pull_request::{Asked, Found, No, Place, Proposal, Writer, compose};
use crate::session::Prepared;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("pr_start", Rule::Turn), ("pr_answer", Rule::Turn), ("pr_stop", Rule::Turn)];

    fn start(sh: &Shared) {
        sh.kept.of::<Work>().left(&here(sh), &sh.out);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let work = sh.kept.of::<Work>();
        // Typed with no more to it, an answer or a stop may be meant for the watch of one that is open.
        if crate::ide_pr_watch::takes_from(sh, m, matches!(work.held().at, At::Question(_))) {
            return true;
        }
        match kind(m) {
            "pr_start" => begin(sh, &work, m),
            "pr_answer" => {
                if let Some((id, p, place)) = work.answer(m, &sh.out) {
                    opening(work, sh.out.clone(), id, p, place);
                }
            }
            "pr_stop" => work.stop(&sh.out),
            _ => return false,
        }
        true
    }

    fn state(sh: &Shared, _p: Option<&Prepared>, v: &mut Value) {
        let work = sh.kept.of::<Work>();
        let st = work.held();
        if !matches!(st.at, At::Idle) {
            v["pr"] = st.message();
        }
    }
}

/// The session and the folder it is asked in: in another one, its question is not asked any more.
fn here(sh: &Shared) -> (String, String) {
    (sh.session.clone(), sh.folder.clone())
}

/// The one that is worked on, for as long as the driver runs.
#[derive(Default)]
struct Work(Mutex<St>);

#[derive(Default)]
struct St {
    /// Its number: what comes of an older one is dropped.
    id: u64,
    at: At,
    /// The repository it was asked for, as the faces name it.
    repo: String,
    here: (String, String),
    stop: Stop,
    place: Option<Place>,
}

#[derive(Default)]
enum At {
    #[default]
    Idle,
    Preparing,
    Question(Box<Proposal>),
    Opening,
}

impl St {
    /// `pr`, as it stands.
    fn message(&self) -> Value {
        let mut v = json!({"type": "pr", "id": self.id, "repo": self.repo});
        v["state"] = json!(match &self.at {
            At::Idle => "closed",
            At::Preparing => "preparing",
            At::Question(p) => {
                v["proposal"] = p.card();
                "question"
            }
            At::Opening => "opening",
        });
        v
    }

    /// The question told to every face: its card, and its words for a face without one.
    fn ask(&self, out: &broadcast::Sender<String>) {
        send(out, self.message());
        if let At::Question(p) = &self.at {
            let words = format!(
                "{}\n\n/pr yes opens it, /pr no leaves it. /pr title WORDS and /pr body WORDS change the text.",
                p.words()
            );
            send(out, json!({"type": "notice", "text": words, "card": "pr"}));
        }
    }
}

impl Work {
    fn held(&self) -> MutexGuard<'_, St> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Its end, said to every face, when it is still the one worked on.
    fn end(&self, id: u64, out: &broadcast::Sender<String>, end: Value, said: &str) {
        let mut st = self.held();
        if st.id != id || matches!(st.at, At::Idle) {
            return;
        }
        st.at = At::Idle;
        st.place = None;
        let mut v = st.message();
        for (k, x) in end.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        send(out, v);
        say(out, said);
    }

    /// Another session or folder is open: what was read for the one before is let go. What is being sent goes on to
    /// its end, which is said.
    fn left(&self, now: &(String, String), out: &broadcast::Sender<String>) {
        let id = {
            let st = self.held();
            if st.here == *now || matches!(st.at, At::Idle | At::Opening) {
                return;
            }
            st.stop.ask();
            st.id
        };
        let said = "The pull request is not asked about any more: another session is open. Nothing was sent.";
        self.end(id, out, json!({"state": "closed", "said": said}), said);
    }

    fn stop(&self, out: &broadcast::Sender<String>) {
        let id = {
            let st = self.held();
            st.stop.ask();
            if matches!(st.at, At::Idle | At::Opening) {
                // How far a push came is for it to say.
                return;
            }
            st.id
        };
        let said = "Not opened: nothing was sent.";
        self.end(id, out, json!({"state": "closed", "said": said}), said);
    }

    /// A new one begins: its number and its stop. None: one is being read or sent, and the faces are told so.
    fn begin(&self, repo: &str, here: (String, String), out: &broadcast::Sender<String>) -> Option<(u64, Stop)> {
        let mut st = self.held();
        if matches!(st.at, At::Preparing | At::Opening) {
            send(out, st.message());
            say(out, "A pull request is being worked on already: /pr stop stops it.");
            return None;
        }
        let stop = Stop::default();
        *st = St { id: st.id + 1, at: At::Preparing, repo: repo.to_string(), here, stop: stop.clone(), place: None };
        send(out, st.message());
        Some((st.id, stop))
    }

    /// All is read and written: the question is put. Dropped when it was stopped meanwhile.
    fn question(&self, id: u64, p: Proposal, place: Place, out: &broadcast::Sender<String>) {
        let mut st = self.held();
        if st.id != id || !matches!(st.at, At::Preparing) {
            return;
        }
        st.at = At::Question(Box::new(p));
        st.place = Some(place);
        st.ask(out);
    }

    /// What a face said of the question: what is to be opened, on a yes.
    fn answer(&self, m: &Value, out: &broadcast::Sender<String>) -> Option<(u64, Proposal, Place)> {
        let mut st = self.held();
        let id = st.id;
        let waits = matches!(st.at, At::Question(_)) && m["id"].as_u64().is_none_or(|i| i == id);
        if !waits {
            // One from a card that is gone changes nothing; one typed is told so.
            if m["id"].is_null() {
                say(out, "No pull request waits for an answer: /pr asks for one.");
            }
            return None;
        }
        if let Some(add) = m["changelog"].as_bool() {
            let session = st.here.0.clone();
            let At::Question(p) = &mut st.at else { return None };
            if !add {
                p.entry = None;
                crate::commit::want_entry(&session, false);
                st.ask(out);
                return None;
            }
            let (p, place) = (p.clone(), st.place.clone()?);
            drop(st);
            let said = format!("{} Nothing was sent.", place.add_entry(&p));
            self.end(id, out, json!({"state": "closed", "said": said}), &said);
            return None;
        }
        if m["yes"] == false {
            if matches!(&st.at, At::Question(p) if p.entry.is_some()) {
                crate::commit::want_entry(&st.here.0, false);
            }
            drop(st);
            self.stop(out);
            return None;
        }
        let At::Question(p) = &mut st.at else { return None };
        if let Err(why) = p.change(m["title"].as_str(), m["body"].as_str()) {
            say(out, &why);
            return None;
        }
        if m["yes"] != true {
            st.ask(out);
            return None;
        }
        let At::Question(p) = std::mem::replace(&mut st.at, At::Opening) else { return None };
        let place = st.place.take()?;
        send(out, st.message());
        Some((id, *p, place))
    }
}

/// Why it ended, for the faces.
fn failed(work: &Work, id: u64, out: &broadcast::Sender<String>, no: &No) {
    let said = no.said();
    let end = match no {
        No::NotTrusted(_) => json!({"state": "failed", "error": said, "kind": "not_trusted"}),
        No::Stopped => json!({"state": "closed", "said": said}),
        No::Said(_) => json!({"state": "failed", "error": said}),
    };
    work.end(id, out, end, &said);
}

/// `pr_start`: what it was given, wherever it was given.
fn asked(m: &Value) -> Result<Asked, String> {
    let mut asked = Asked::read(m["words"].as_str().unwrap_or(""))?;
    let word = |k: &str| m[k].as_str().map(str::trim).filter(|w| !w.is_empty()).map(str::to_string);
    asked.base = word("base").or(asked.base);
    asked.remote = word("remote").or(asked.remote);
    asked.ready = m["ready"].as_bool().unwrap_or(asked.ready);
    Ok(asked)
}

fn begin(sh: &Shared, work: &Arc<Work>, m: &Value) {
    let repo = m["repo"].as_str().unwrap_or("");
    let ready = asked(m).and_then(|a| crate::ide_git::dir_of(&sh.side, repo).map(|d| (a, d)));
    let (asked, dir) = match ready {
        Ok(r) => r,
        Err(why) => return say(&sh.out, &why),
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    let Some((id, stop)) = work.begin(repo, here(sh), &sh.out) else { return };
    let place = Place {
        dir,
        data: sh.paths.data.clone(),
        root: sh.workspace.root().to_path_buf(),
        forges: crate::ide_settings::current(sh).value(&ca_settings::schema::FORGES),
        path: crate::pull_request::search_path(),
        window: true,
        stop: stop.clone(),
    };
    let window = sh.crew.lock().ok().and_then(|c| c.as_ref().map(|c| c.window.clone())).unwrap_or_default();
    let writer = Writer { gateway: sh.gateway.clone(), model: sh.was.model.clone(), window };
    let (work, out) = (work.clone(), sh.out.clone());
    let entry = crate::commit::entry_wanted(&sh.session);
    rt.spawn(async move {
        let ready = asked.ready;
        let there = place.clone();
        let read = tokio::task::spawn_blocking(move || match there.facts(&asked)? {
            Found::Open(said) => Err(No::Said(said)),
            Found::Ready(f) => there.material(&f).map(|m| (*f, m)),
        });
        let (facts, mut material) = match read.await {
            Ok(Ok(r)) => r,
            Ok(Err(no)) => return failed(&work, id, &out, &no),
            Err(e) => return failed(&work, id, &out, &No::Said(format!("It ended unexpectedly: {e}"))),
        };
        material.changelog = material.changelog.filter(|_| entry);
        tokio::select! {
            p = compose(Some(writer), facts, &material, ready) => work.question(id, p, place, &out),
            () = stop.wait() => failed(&work, id, &out, &No::Stopped),
        }
    });
}

/// The yes: sent and opened beside the driver's loop.
fn opening(work: Arc<Work>, out: broadcast::Sender<String>, id: u64, p: Proposal, place: Place) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    rt.spawn(async move {
        match tokio::task::spawn_blocking(move || place.open(&p)).await {
            Ok(Ok((made, said))) => {
                let end = json!({"state": "opened", "url": made.url, "number": made.number, "said": said});
                work.end(id, &out, end, &said);
            }
            Ok(Err(no)) => failed(&work, id, &out, &no),
            Err(e) => failed(&work, id, &out, &No::Said(format!("It ended unexpectedly: {e}"))),
        }
    });
}

/// Whether a typed `/pr …` (as [`typed`] made it) is the chat's own. Where the person or the project has a `/pr`, only
/// what answers one that is worked on is: the rest goes to theirs, as it did before there was one here.
pub fn takes(sh: &Shared, m: &Value, line: &str, sources: &[ca_agent::library::Source]) -> bool {
    let begins = matches!(kind(m), "pr_start" | "pr_watch_start");
    let busy = !matches!(sh.kept.of::<Work>().held().at, At::Idle) || crate::ide_pr_watch::busy(sh);
    let answers = !begins && busy;
    answers || crate::pull_request::is_ours(line, sources)
}

/// What a line `/pr …` of the chat is, as a face's own message.
pub fn typed(words: &str) -> Value {
    let words = words.trim();
    if let Some(watch) = crate::ide_pr_watch::typed(words) {
        return watch;
    }
    if words == "changelog" || words == "no changelog" {
        return json!({"type": "pr_answer", "changelog": words == "changelog"});
    }
    let (first, rest) = words.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((words, ""));
    match (first, rest.is_empty()) {
        ("yes" | "no", true) => json!({"type": "pr_answer", "yes": first == "yes"}),
        ("title" | "body", false) => json!({"type": "pr_answer", first: rest}),
        // Typed, it stops all of `/pr`: the watch of an open one too.
        ("stop", true) => json!({"type": "pr_stop", "watch": true}),
        _ => json!({"type": "pr_start", "words": words}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(rx: &mut broadcast::Receiver<String>) -> Vec<Value> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|t| serde_json::from_str(&t).expect("json")).collect()
    }

    fn place() -> Place {
        Place {
            dir: "x".into(),
            data: "x".into(),
            root: "x".into(),
            forges: Value::Null,
            path: Default::default(),
            window: true,
            stop: Stop::default(),
        }
    }

    fn at(s: &str) -> (String, String) {
        (s.to_string(), "folder".to_string())
    }

    /// One whose question waits, and what the faces were told so far read away.
    fn waiting(w: &Work, out: &broadcast::Sender<String>, rx: &mut broadcast::Receiver<String>) -> u64 {
        let (id, _) = w.begin("", at("s1"), out).expect("begun");
        w.question(id, Proposal::sample(), place(), out);
        got(rx);
        id
    }

    #[test]
    fn a_line_typed_is_the_faces_own_message() {
        assert_eq!(typed(" dev ready "), json!({"type": "pr_start", "words": "dev ready"}));
        assert_eq!(typed("yes"), json!({"type": "pr_answer", "yes": true}));
        assert_eq!(typed("no"), json!({"type": "pr_answer", "yes": false}));
        assert_eq!(typed("title fix: a b"), json!({"type": "pr_answer", "title": "fix: a b"}));
        assert_eq!(typed("stop"), json!({"type": "pr_stop", "watch": true}));
        assert_eq!(typed("watch 5"), json!({"type": "pr_watch_start", "tries": 5}));
        assert_eq!(typed("changelog"), json!({"type": "pr_answer", "changelog": true}));
        assert_eq!(typed("no changelog"), json!({"type": "pr_answer", "changelog": false}));
        // A yes with more words is none.
        assert_eq!(typed("yes please")["type"], "pr_start");
        let a = asked(&json!({"words": "dev", "ready": true, "remote": "fork"})).expect("asked");
        assert_eq!(a, Asked { base: Some("dev".into()), remote: Some("fork".into()), ready: true });
        assert!(asked(&json!({"words": "yes please"})).is_err());
    }

    #[test]
    fn the_question_goes_to_every_face_as_a_card_and_as_words_and_only_a_yes_opens() {
        let (w, (out, mut rx)) = (Work::default(), broadcast::channel(64));
        let (id, _) = w.begin("sub", at("s1"), &out).expect("begun");
        assert!(w.begin("", at("s1"), &out).is_none(), "one at a time");
        assert!(w.answer(&json!({"id": id, "yes": true}), &out).is_none(), "nothing was asked yet");
        got(&mut rx);
        w.question(id, Proposal::sample(), place(), &out);
        let said = got(&mut rx);
        assert_eq!(
            (&said[0]["type"], &said[0]["state"], &said[0]["repo"]),
            (&json!("pr"), &json!("question"), &json!("sub"))
        );
        assert_eq!(said[0]["proposal"]["title"], "feat: two");
        assert_eq!((&said[1]["type"], &said[1]["card"]), (&json!("notice"), &json!("pr")));
        assert!(said[1]["text"].as_str().expect("text").contains("/pr yes opens it"));
        assert!(!said.iter().any(|m| m.to_string().contains("s3cret")));
        // Another's answer, and one that is neither yes nor no.
        assert!(w.answer(&json!({"id": id + 1, "yes": true}), &out).is_none());
        assert!(w.answer(&json!({"id": id, "yes": "true"}), &out).is_none());
        assert!(w.answer(&json!({"id": id, "title": "  ", "yes": true}), &out).is_none(), "a title is needed");
        got(&mut rx);
        assert!(w.answer(&json!({"title": "mine"}), &out).is_none());
        assert_eq!(got(&mut rx)[0]["proposal"]["title"], "mine", "changed, and asked again");
        let (_, p, ..) = w.answer(&json!({"id": id, "yes": true, "body": "B"}), &out).expect("yes");
        assert_eq!((p.text.title.as_str(), p.text.body.as_str()), ("mine", "B"));
        assert_eq!(got(&mut rx)[0]["state"], "opening");
        assert!(w.answer(&json!({"id": id, "yes": true}), &out).is_none(), "once");
        w.end(id, &out, json!({"state": "opened", "url": "u"}), "Opened.");
        let end = got(&mut rx);
        assert_eq!((&end[0]["state"], &end[1]["text"]), (&json!("opened"), &json!("Opened.")));
    }

    #[test]
    fn a_no_a_stop_and_another_session_leave_nothing_waiting() {
        let (w, (out, mut rx)) = (Work::default(), broadcast::channel(64));
        for how in 0..3 {
            let id = waiting(&w, &out, &mut rx);
            match how {
                0 => assert!(w.answer(&json!({"id": id, "yes": false}), &out).is_none()),
                1 => w.stop(&out),
                _ => {
                    w.left(&at("s1"), &out);
                    assert!(got(&mut rx).is_empty(), "the same session is not another");
                    w.left(&at("s2"), &out);
                }
            }
            let said = got(&mut rx);
            assert_eq!(said[0]["state"], "closed", "{how}");
            assert!(said[1]["text"].as_str().expect("text").to_lowercase().contains("nothing was sent"));
            assert!(w.answer(&json!({"yes": true}), &out).is_none(), "{how}");
            got(&mut rx);
        }
        // Stopped while it was read: what comes of it later is not asked.
        let (id, stop) = w.begin("", at("s1"), &out).expect("begun");
        w.stop(&out);
        assert!(stop.asked());
        got(&mut rx);
        w.question(id, Proposal::sample(), place(), &out);
        assert!(got(&mut rx).is_empty());
    }
}
