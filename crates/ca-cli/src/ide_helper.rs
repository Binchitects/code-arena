//! The PET's quick chat: a short answer to a short question, beside the session and never in it.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The PET's quick chat"). All are answered while a turn runs too.
//!
//! What the box is asked goes one of two ways. A line that asks what the program knows itself (what runs, what waits,
//! stop, remind me: `ide_helper/words.rs`) is answered from the program, and no server is asked anything. The rest goes
//! to a model (`ca_agent::quick`), which can only talk: no tool is sent, and nothing it says is acted on here.
//!
//! The talk is kept as a session of its own under the PET's own folder (`resident::own_folder`), plan mode, never sent
//! to Arena's chats, and never run as a session: it is where a later start reads the talk from. It is taken up again
//! within [`QUIET`], else a new one begins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use ca_agent::quick::{self, Answer, Asked, Exchange, Quick};
use ca_core::job::{Job, Kind, State};
use ca_llm::{Message, Role};
use ca_session::live;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send, send_to};
use words::Wish;

pub mod reminders;
mod words;

/// After how long of nothing asked the next question begins a new talk.
const QUIET: Duration = Duration::from_secs(12 * 3600);
/// The words of an answer are sent this often at most, the first of them at once.
const PACE: Duration = Duration::from_millis(50);
/// No word after this long, and another answer of the same model is being written: the person is told so.
const WAITS: Duration = Duration::from_millis(1_500);
/// No word after this long, and no reason known: the person is told what it most often is.
const SILENT: Duration = Duration::from_secs(5);
/// The most of a file that goes with a question, and the most files.
const MOST_FILE: usize = 24 * 1024;
const MOST_FILES: usize = 5;
/// The most that a question is told of what is at work: things, and characters of each.
const MOST_AT_WORK: usize = 6;
const MOST_TITLE: usize = 80;
/// The most exchanges read back.
const MOST_BACK: i64 = 30;

/// This area in the driver.
pub struct Here;

#[derive(Default)]
struct Mine {
    /// Which listener of the driver's messages is the one: another session's has another.
    listener: AtomicU64,
    work: Mutex<Work>,
    /// The question of each face that a model is answering, by its key.
    asking: Mutex<HashMap<Option<u64>, (String, AbortHandle)>>,
    talk: Mutex<Talk>,
    bell: OnceLock<reminders::Bell>,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mine {
    /// The reminders are read again by the thread that tells them: it sleeps without end while it knows of none, and
    /// does not see one that another program kept.
    fn ring(&self) {
        if let Some(b) = self.bell.get() {
            b.ring();
        }
    }

    /// The face's question ended: `key`'s, or whichever it is. True: there was one.
    fn stop(&self, face: Option<u64>, key: Option<&str>) -> bool {
        let mut asking = held(&self.asking);
        if key.is_some_and(|k| asking.get(&face).is_none_or(|(had, _)| had != k)) {
            return false;
        }
        asking.remove(&face).map(|(_, task)| task.abort()).is_some()
    }
}

/// What the session does now, as the driver told every face.
#[derive(Debug, Default, PartialEq)]
struct Work {
    turn: bool,
    /// The questions that wait, each with its message's kind and number.
    asks: Vec<((&'static str, String), String)>,
}

impl Work {
    const HEARD: &'static [&'static str] =
        &["turn_start", "turn_end", "ask", "answered", "question", "question_closed", "vm_login", "vm_login_done"];

    /// By its first bytes: every message of every turn passes here as text.
    fn wants(text: &str) -> bool {
        let kind = text.strip_prefix("{\"type\":\"").and_then(|t| t.split('"').next());
        kind.is_some_and(|k| Self::HEARD.contains(&k))
    }

    fn take(&mut self, m: &Value) {
        if m["replay"] == true {
            return;
        }
        let id = m["id"].to_string();
        let word = |k: &str| m[k].as_str().unwrap_or("");
        match kind(m) {
            "turn_start" => self.turn = true,
            // What the turn asked is no longer asked.
            "turn_end" => *self = Work::default(),
            "ask" => self.asks("ask", id, format!("Allow {}? {}", word("tool"), word("subject"))),
            "question" => {
                let first = m["questions"][0]["question"].as_str().unwrap_or("The agent asks something.");
                self.asks("question", id, first.to_string());
            }
            "vm_login" => self.asks("vm_login", id, "A virtual machine asks for a login.".into()),
            "answered" => self.over("ask", &id),
            "question_closed" => self.over("question", &id),
            "vm_login_done" => self.over("vm_login", &id),
            _ => {}
        }
    }

    fn asks(&mut self, what: &'static str, id: String, words: String) {
        self.over(what, &id);
        self.asks.push(((what, id), short(&words, 200)));
    }

    fn over(&mut self, what: &str, id: &str) {
        self.asks.retain(|((k, i), _)| (*k, i.as_str()) != (what, id));
    }
}

/// The talk, and the session it is kept in.
#[derive(Default)]
struct Talk {
    /// Read from the store already, or begun here.
    begun: bool,
    session: Option<String>,
    quick: Quick,
    /// When its last answer came, in milliseconds since 1970.
    last: i64,
}

/// What kind of kept value marks the talk's session, and what it says of one that goes on and one that was ended.
const KEPT: &str = "pet";
const OPEN: &str = "1";
const ENDED: &str = "0";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn quiet(last: i64) -> bool {
    now_ms() - last > QUIET.as_millis() as i64
}

/// The folder the talks are kept under, no project's. The PET's own tasks work there too: a talk is told from a session
/// of theirs by what is kept with it ([`KEPT`]).
fn talk_folder(data: &Path) -> String {
    crate::resident::own_folder(data).display().to_string()
}

/// Where talks were kept at first: still read, so that one goes on.
fn talk_folder_before(data: &Path) -> String {
    data.join("pet").display().to_string()
}

/// The most sessions under the PET's folder that are looked at for the talk, the newest first.
const LOOKED_AT: usize = 50;

/// Whether this process answers the person's own window, or the PET's card for the process that stays, and not a page's
/// or an editor's, which has its folder's session alone.
fn is_own() -> bool {
    crate::overview::sees_all() || crate::remote_face::quiet()
}

impl Talk {
    /// The talk as it goes on: the one of the store when it is recent, else a new one.
    fn now<'a>(sh: &Shared, mine: &'a Mine) -> MutexGuard<'a, Talk> {
        let mut talk = held(&mine.talk);
        if !talk.begun {
            *talk = Talk::read(sh).unwrap_or_default();
            talk.begun = true;
        } else if talk.last > 0 && quiet(talk.last) {
            *talk = Talk { begun: true, ..Default::default() };
        }
        talk
    }

    fn read(sh: &Shared) -> Option<Talk> {
        let store = held(&sh.store);
        let kept = |s: &ca_session::Summary| store.kept(&s.id, KEPT).ok().flatten();
        let last = |folder: String| -> Option<ca_session::Summary> {
            store.list(&folder, LOOKED_AT).ok()?.into_iter().find(|s| kept(s).is_some())
        };
        let (now, before) = (last(talk_folder(&sh.paths.data)), last(talk_folder_before(&sh.paths.data)));
        let s = now.into_iter().chain(before).max_by_key(|s| s.updated)?;
        if quiet(s.updated) || kept(&s).as_deref() != Some(OPEN) {
            return None;
        }
        let page = store.page(&s.id, MOST_BACK, None).ok()?;
        let all: Vec<&Message> = page.messages.iter().map(|m| &m.message).collect();
        let pairs = all.windows(2).filter(|w| (w[0].role, w[1].role) == (Role::User, Role::Assistant));
        let past = pairs.map(|w| Exchange::kept(w[0].content.clone(), w[1].content.clone())).collect();
        Some(Talk { begun: true, session: Some(s.id), quick: Quick::of(past), last: s.updated })
    }

    /// An answer added to the talk, and to its session. What the store does not take is only not there later.
    fn keep(&mut self, sh: &Shared, model: &str, e: Exchange) {
        self.last = now_ms();
        let store = held(&sh.store);
        let made = || -> ca_session::Result<String> {
            let id = store.create(&talk_folder(&sh.paths.data), model, "plan")?;
            store.set_chat_off(&id, true)?;
            store.set_kept(&id, KEPT, Some(OPEN))?;
            Ok(id)
        };
        let kept = match &self.session {
            Some(id) => Ok(id.clone()),
            None => made(),
        }
        .and_then(|id| {
            store.append(&id, &Message::user(e.words.clone()), true)?;
            store.append(&id, &Message::assistant(e.said.clone()), false)?;
            Ok(id)
        });
        drop(store);
        match kept {
            Ok(id) => self.session = Some(id),
            Err(why) => crate::log::line(&format!("the quick chat was not kept: {why}")),
        }
        self.quick.keep(e);
    }

    /// The next question begins a new one, also after a restart.
    fn end(sh: &Shared, mine: &Mine) {
        let had = std::mem::replace(&mut *Talk::now(sh, mine), Talk { begun: true, ..Default::default() });
        if let Some(id) = had.session {
            let _ = held(&sh.store).set_kept(&id, KEPT, Some(ENDED));
        }
    }
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("pet_ask", Rule::Turn),
        ("pet_stop", Rule::Turn),
        ("pet_new", Rule::Turn),
        ("pet_history", Rule::Turn),
        ("pet_remind", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        let mine = sh.kept.of::<Mine>();
        listen(sh, &mine);
        mine.bell.get_or_init(|| {
            let (out, at) = (sh.out.clone(), tokio::runtime::Handle::current());
            reminders::watch(sh.paths.data.clone(), move |t| {
                at.spawn(on_the_desktop(t.one.text.clone(), t.late));
                send(&out, told(&t));
            })
        });
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, mine, face) = (sh.clone(), sh.kept.of::<Mine>(), asked_by(m));
        match kind(m) {
            "pet_ask" => ask(sh, mine, face, m),
            "pet_stop" => {
                mine.stop(face, Some(m["key"].as_str().unwrap_or_default()));
            }
            "pet_new" => {
                mine.stop(face, None);
                tokio::task::spawn_blocking(move || Talk::end(&sh, &mine));
            }
            "pet_history" => {
                // The person is at the box: the reminders another program kept and left are this one's to tell from now.
                mine.ring();
                // Whoever asks for it is about to write: the server's connection is made meanwhile.
                let (gateway, model) = (sh.gateway.clone(), sh.was.model.clone());
                tokio::spawn(async move { gateway.warm(&model).await });
                tokio::task::spawn_blocking(move || {
                    let items: Vec<Value> = Talk::now(&sh, &mine).quick.past().iter().map(shown).collect();
                    let others = elsewhere(&sh);
                    let count = |s: live::State| others.iter().filter(|o| o.1 == s).count();
                    let v = json!({"type": "pet_history", "items": items, "reminders": reminders::list(&sh.paths.data),
                        "elsewhere": {"working": count(live::State::Working), "waiting": count(live::State::Waiting)}});
                    send_to(&sh.out, face, v);
                });
            }
            "pet_remind" => {
                let m = m.clone();
                tokio::task::spawn_blocking(move || {
                    let v = remind(&sh.paths.data, &m);
                    mine.ring();
                    // Whichever of the two is there at its time tells it.
                    crate::resident::ring(&sh.paths.data);
                    send_to(&sh.out, face, v);
                });
            }
            _ => return false,
        }
        true
    }
}

fn shown(e: &Exchange) -> Value {
    json!({"text": e.words, "said": e.said})
}

/// Follows what every face is told, until another listener begins.
fn listen(sh: &Shared, mine: &Arc<Mine>) {
    let own = mine.listener.fetch_add(1, Ordering::SeqCst) + 1;
    *held(&mine.work) = Work::default();
    let (mine, mut heard) = (mine.clone(), sh.out.subscribe());
    tokio::spawn(async move {
        loop {
            let m = heard.recv().await;
            if mine.listener.load(Ordering::SeqCst) != own {
                return;
            }
            match m {
                Ok(text) if Work::wants(&text) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        held(&mine.work).take(&v);
                        // Another program may have kept a reminder and gone: looked for when work ends here.
                        if kind(&v) == "turn_end" && v["replay"] != true {
                            mine.ring();
                        }
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

/// `pet_ask`: answered by the program where the line asks what it knows, else by a model.
fn ask(sh: Shared, mine: Arc<Mine>, face: Option<u64>, m: &Value) {
    let key = m["key"].as_str().unwrap_or_default().to_string();
    let words = m["text"].as_str().unwrap_or_default().to_string();
    let files: Vec<String> =
        m["files"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
    send_to(&sh.out, face, json!({"type": "pet_taken", "key": key}));
    let wish = if files.is_empty() { words::wish(&words) } else { None };
    if let Some(wish) = wish {
        tokio::task::spawn_blocking(move || {
            if wish == Wish::Stop(String::new()) && mine.stop(face, None) {
                return send_to(&sh.out, face, rows(&key, "Stopped the answer.", Vec::new()));
            }
            let v = by_itself(&sh, &mine, &key, wish);
            send_to(&sh.out, face, v);
        });
        return;
    }
    // A newer question takes the older one's place.
    mine.stop(face, None);
    // Held until the question is among those asked, so that it is not taken out before it is in.
    let mut asking = held(&mine.asking);
    let (mine2, key2) = (mine.clone(), key.clone());
    let task = tokio::spawn(async move {
        let said = asked(&sh, &mine2, face, &key2, words, files).await;
        // Stopped, or another's place taken meanwhile: answered by nothing.
        {
            let mut asking = held(&mine2.asking);
            if asking.get(&face).is_none_or(|(k, _)| *k != key2) {
                return;
            }
            asking.remove(&face);
        }
        let ms = |d: Duration| d.as_millis() as u64;
        let v = match said {
            Ok(a) => {
                let v = json!({"type": "pet_said", "key": key2, "text": a.text, "ms": ms(a.took),
                    "first_ms": a.first.map(ms), "cut": a.cut,
                    "usage": {"prompt": a.usage.prompt, "cached": a.usage.cached, "completion": a.usage.completion}});
                // Before it is said: the next question may come at once, and goes on from this one.
                let sh = sh.clone();
                let kept = move || Talk::now(&sh, &mine2).keep(&sh, &sh.was.model, a.exchange);
                let _ = tokio::task::spawn_blocking(kept).await;
                v
            }
            Err(e) => json!({"type": "pet_said", "key": key2, "error": e}),
        };
        send_to(&sh.out, face, v);
    });
    asking.insert(face, (key, task.abort_handle()));
}

/// The model's words on their way to the face.
struct Words(mpsc::UnboundedSender<(bool, String)>);

impl ca_llm::Sink for Words {
    fn text(&mut self, delta: &str) {
        let _ = self.0.send((true, delta.to_string()));
    }

    fn notice(&mut self, text: &str) {
        let _ = self.0.send((false, text.to_string()));
    }
}

/// Whom a question is asked of, and with what of the session's.
struct To<'a> {
    gateway: ca_llm::Gateway,
    /// The session's model, and the one that the question goes to (the route's, where there is one).
    own: &'a str,
    model: String,
    tags: &'a [String],
    hooks: &'a ca_agent::hooks::Hooks,
    secrets: &'a ca_tools::secrets::Secrets,
}

impl To<'_> {
    /// The question asked. Where the server refuses its pictures, the session's own model looks at them, when it was
    /// another one's; else it is asked once more with their names alone (`named`: its files so). It is not lost for them.
    async fn ask(mut self, quick: &Quick, mut asked: Asked, named: String, sink: &mut Words) -> Result<Answer, String> {
        loop {
            let again = asked.clone();
            let said = quick.ask(&self.gateway, self.own, self.tags, self.hooks, self.secrets, asked, sink).await;
            if said.is_ok() || again.images.is_empty() || self.gateway.sees_pictures(&self.model).sent() {
                return said;
            }
            asked = again;
            let model = &self.model;
            if model != self.own && self.gateway.sees_pictures(self.own).sent() {
                ca_llm::Sink::notice(sink, &format!("{model} refused the pictures: {} looks at them.", self.own));
                self.gateway.router.keep_model(&["quick"]);
                self.model = self.own.to_string();
            } else {
                let said = format!("{model} refused the pictures: it is asked again with their names only.");
                ca_llm::Sink::notice(sink, &said);
                asked.files.clone_from(&named);
                asked.images.clear();
            }
        }
    }
}

async fn asked(
    sh: &Shared,
    mine: &Arc<Mine>,
    face: Option<u64>,
    key: &str,
    words: String,
    files: Vec<String>,
) -> Result<Answer, String> {
    let model = sh.gateway.router.get("quick").and_then(|r| r.model.clone()).unwrap_or_else(|| sh.was.model.clone());
    let (sh2, mine2) = (sh.clone(), mine.clone());
    if !files.is_empty() && !is_own() {
        return Err("Files go with a question from the program's own window only. Use the chat's box for them.".into());
    }
    let made = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let (mut gateway, mut model) = (sh2.gateway.clone(), model);
        let mut shown = given(&files, true)?;
        // The route's model is passed over for pictures by its list's word: the session's own can look.
        let own = &sh2.was.model;
        if shown.pictures
            && model != *own
            && gateway.sees_pictures(&model).says_no()
            && gateway.sees_pictures(own).sent()
        {
            gateway.router.keep_model(&["quick"]);
            model.clone_from(own);
        }
        // The same with its pictures named: for a server that refuses them.
        let named = if shown.pictures { given(&files, false)?.text } else { String::new() };
        let unseen = shown.pictures && !gateway.sees_pictures(&model).sent();
        if unseen {
            shown = Given { text: named.clone(), ..Default::default() };
        }
        let quick = Talk::now(&sh2, &mine2).quick.clone();
        let (jobs, others) = (at_work(&sh2), elsewhere(&sh2));
        let note = note(chrono::Local::now().naive_local(), &held(&mine2.work), &jobs, &others);
        Ok((gateway, model, quick, Asked { words, note, files: shown.text, images: shown.images }, named, unseen))
    });
    let (gateway, model, quick, asked, named, unseen) = made.await.map_err(|e| e.to_string())??;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut sink = Words(tx);
    if unseen {
        ca_llm::Sink::notice(&mut sink, &format!("{model} cannot see images: it gets their names only."));
    }
    let to = To {
        gateway,
        own: &sh.was.model,
        model: model.clone(),
        tags: &sh.tags,
        hooks: &sh.hooks,
        secrets: &sh.secrets,
    };
    let answer = to.ask(&quick, asked, named, &mut sink);
    tokio::pin!(answer);
    let told = |kind: &str, field: &str, text: &str| {
        let mut v = json!({"type": kind, "key": key});
        v[field] = json!(text);
        send_to(&sh.out, face, v);
    };
    // The first word is sent as it comes, those after it together, `PACE` apart.
    let mut unsent = String::new();
    let mut sent: Option<tokio::time::Instant> = None;
    let begun = tokio::time::Instant::now();
    let mut waits = Some(begun + WAITS);
    let take = |(is_text, text): (bool, String), unsent: &mut String, sent: &mut Option<tokio::time::Instant>| {
        if !is_text {
            return told("pet_note", "text", &text);
        }
        unsent.push_str(&text);
        if !unsent.is_empty() && sent.is_none_or(|at| at.elapsed() >= PACE) {
            told("pet_words", "delta", &std::mem::take(unsent));
            *sent = Some(tokio::time::Instant::now());
        }
    };
    let said = loop {
        let due = if unsent.is_empty() { None } else { sent.map(|at| at + PACE) };
        let next = if sent.is_none() { waits } else { due };
        let moment = async move {
            match next {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            Some(got) = rx.recv() => {
                // The gateway's own word on why it waits stands.
                if !got.0 {
                    waits = None;
                }
                take(got, &mut unsent, &mut sent);
            }
            said = &mut answer => break said,
            () = moment => if sent.is_none() {
                let first = waits.take() == Some(begun + WAITS);
                let busy = held(&mine.work).turn && sh.was.model == model
                    || elsewhere(sh).iter().any(|o| o.1 == live::State::Working && o.2 == model);
                if busy {
                    told("pet_note", "text", "The model is writing another answer: this one waits in its line.");
                } else if first {
                    waits = Some(begun + SILENT);
                } else {
                    told(
                        "pet_note",
                        "text",
                        "No word yet. A server that has not used the model for a while loads it first, which can take a \
                         minute or two.",
                    );
                }
            } else {
                told("pet_words", "delta", &std::mem::take(&mut unsent));
                sent = Some(tokio::time::Instant::now());
            },
        }
    };
    while let Ok(got) = rx.try_recv() {
        take(got, &mut unsent, &mut sent);
    }
    if !unsent.is_empty() {
        told("pet_words", "delta", &unsent);
    }
    crate::ide_chat::pickers::tell_sight(sh);
    said
}

/// The files given with a question, as the model reads them.
#[derive(Debug, Default, PartialEq)]
struct Given {
    text: String,
    images: Vec<String>,
    /// There are pictures among them, shown or only named.
    pictures: bool,
}

/// The files given with a question, its pictures shown (`sent`) or only named; the first that cannot go, and why.
fn given(paths: &[String], sent: bool) -> Result<Given, String> {
    if paths.len() > MOST_FILES {
        return Err(format!("{MOST_FILES} files go with one question at most."));
    }
    let (mut text, mut images, mut pictures) = (Vec::new(), Vec::new(), false);
    for path in paths {
        let path = Path::new(path);
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let no = |why: &str| Err(format!("{name} {why}"));
        let real = match std::fs::canonicalize(path) {
            Ok(r) => r,
            Err(e) => return no(&format!("could not be read: {e}")),
        };
        if ca_tools::text::holds_secrets(&path.to_string_lossy()) || crate::ask_change::secret(&real) {
            return no("may hold secrets, so it is not sent to the model.");
        }
        if real.is_dir() {
            return no("is a folder. Drop the files that the question is about, or make it a task.");
        }
        if !real.is_file() {
            return no("is no file that can be read.");
        }
        if let Some(p) = ca_agent::pictures::Picture::read(&real, &name)? {
            pictures = true;
            if !sent {
                text.push(quick::file(&name, ca_agent::pictures::UNSEEN));
                continue;
            }
            if images.len() >= ca_agent::pictures::MOST {
                return no("is one picture too many for one question.");
            }
            images.push(p.url);
            continue;
        }
        match read_text(&real) {
            Err(e) => return no(&format!("could not be read: {e}")),
            Ok(None) => return no("is neither text nor a picture that the model could read."),
            Ok(Some((words, cut))) => {
                let more = if cut { "\n(Code Arena: the file goes on; only its first 24 KB are given.)" } else { "" };
                text.push(quick::file(&name, &(words + more)));
            }
        }
    }
    Ok(Given { text: text.join("\n\n"), images, pictures })
}

/// A file's first [`MOST_FILE`] bytes as text, and whether there is more of it; none: it is not text.
fn read_text(path: &PathBuf) -> std::io::Result<Option<(String, bool)>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MOST_FILE as u64 + 1).read_to_end(&mut bytes)?;
    let cut = bytes.len() > MOST_FILE;
    bytes.truncate(MOST_FILE);
    if bytes.contains(&0) {
        return Ok(None);
    }
    let whole = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        // Cut within a letter.
        Err(e) if cut && e.error_len().is_none() => e.valid_up_to(),
        Err(_) => return Ok(None),
    };
    bytes.truncate(whole);
    Ok(String::from_utf8(bytes).ok().map(|t| (t, cut)))
}

fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).chain(['…']).collect()
}

/// The jobs at work or waiting, the newest first.
fn at_work(sh: &Shared) -> Vec<Job> {
    crate::ide_jobs::list(sh).into_iter().filter(|j| !j.state.ended()).collect()
}

/// The sessions that other programs on this machine work in: the title, how each stands and its model. For the
/// person's own window only: a page has its folder's session.
fn elsewhere(sh: &Shared) -> Vec<(String, live::State, String)> {
    if !is_own() {
        return Vec::new();
    }
    let own = std::process::id();
    let mut all = live::read(&live::folder(&sh.paths.data.join("sessions.db")));
    all.retain(|l| l.pid != own && l.session != sh.session && l.state != live::State::Idle);
    let store = held(&sh.store);
    let of = |l: live::Live| {
        let s = store.summary(&l.session).ok();
        let (title, model) = s.map(|s| (s.title, s.model)).unwrap_or_default();
        (if title.is_empty() { "A session".to_string() } else { title }, l.state, model)
    };
    all.into_iter().map(of).collect()
}

/// What a question is told of now: the time, and what is at work. It is data, and says so in the fixed prompt.
fn note(now: chrono::NaiveDateTime, work: &Work, jobs: &[Job], elsewhere: &[(String, live::State, String)]) -> String {
    let mut out = format!("it is {}.", now.format("%Y-%m-%d %H:%M, %A"));
    let some = |all: Vec<String>| {
        let more = all.len().saturating_sub(MOST_AT_WORK);
        let mut said = all.into_iter().take(MOST_AT_WORK).collect::<Vec<_>>().join("; ");
        if more > 0 {
            said.push_str(&format!("; and {more} more"));
        }
        said
    };
    let mut works: Vec<String> = work.turn.then(|| "the agent's answer in the chat".to_string()).into_iter().collect();
    works.extend(jobs.iter().map(|j| format!("\"{}\" ({})", short(&j.title, MOST_TITLE), j.kind.name())));
    if works.is_empty() {
        out.push_str(" Nothing is at work in this window.");
    } else {
        out.push_str(&format!(" At work in this window: {}.", some(works)));
    }
    let waits = waiting(work, jobs);
    if !waits.is_empty() {
        let waits = waits.into_iter().map(|(w, _)| format!("\"{}\"", short(&w, MOST_TITLE))).collect();
        out.push_str(&format!(" Waiting for the person's answer: {}.", some(waits)));
    }
    if !elsewhere.is_empty() {
        out.push_str(&format!(" Sessions at work in other windows: {}.", elsewhere.len()));
    }
    out
}

/// What waits for the person in this window, and the job that asks.
fn waiting<'a>(work: &Work, jobs: &'a [Job]) -> Vec<(String, Option<&'a Job>)> {
    let own = work.asks.iter().map(|(_, w)| (w.clone(), None));
    let theirs = jobs.iter().filter(|j| j.state == State::Waiting).map(|j| {
        let asks = j.question.as_deref().and_then(|q| q.lines().next()).unwrap_or("It waits for an answer.");
        (format!("{}: {}", short(&j.title, MOST_TITLE), short(asks, 200)), Some(j))
    });
    own.chain(theirs).collect()
}

fn rows(key: &str, title: &str, rows: Vec<Value>) -> Value {
    json!({"type": "pet_rows", "key": key, "title": title, "rows": rows})
}

fn may_stop(j: &Job) -> bool {
    !j.state.ended() && !(j.kind == Kind::Schedule && j.state == State::Waiting)
}

fn row_of(j: &Job) -> Value {
    json!({"text": short(&j.title, 200), "job": j.id, "kind": j.kind.name(),
           "state": if j.state == State::Waiting { "waiting" } else { "running" }, "stop": may_stop(j)})
}

/// What the program answers by itself.
fn by_itself(sh: &Shared, mine: &Mine, key: &str, wish: Wish) -> Value {
    match wish {
        Wish::Runs | Wish::Waits => {
            let (jobs, others) = (at_work(sh), elsewhere(sh));
            said_of(key, wish == Wish::Waits, &held(&mine.work), &jobs, &others)
        }
        Wish::Stop(named) => {
            let jobs = at_work(sh);
            let (v, id) = stops(key, &named, &held(&mine.work), &jobs);
            if let Some(id) = id {
                sh.post(json!({"type": "job_stop", "id": id}));
            }
            v
        }
        Wish::Remind(line) => {
            let now = chrono::Local::now().naive_local();
            let read = words::reminder(&line, now).and_then(|s| {
                let at = s.at.and_local_timezone(chrono::Local).earliest();
                let at = at.ok_or("The clock is set forward over that time. Say another.")?.timestamp_millis();
                Ok((s, at))
            });
            match read {
                Err(e) => rows(key, &e, Vec::new()),
                Ok((s, at)) => {
                    let when = words::said(s.at, now);
                    let row = json!({"text": short(&s.text, 200), "remind": {"text": s.text, "at": at}});
                    rows(key, &format!("Remind you {when}?"), vec![row])
                }
            }
        }
        Wish::Reminders => {
            let all = reminders::list(&sh.paths.data);
            let title = if all.is_empty() { "No reminder waits." } else { "Your reminders:" };
            rows(key, title, all.iter().map(reminder_row).collect())
        }
    }
}

/// What runs, or only what waits.
fn said_of(key: &str, only_waits: bool, work: &Work, jobs: &[Job], others: &[(String, live::State, String)]) -> Value {
    let waits = waiting(work, jobs);
    let word = |s: live::State| if s == live::State::Waiting { "waiting" } else { "running" };
    let others = others.iter().filter(|o| !only_waits || o.1 == live::State::Waiting);
    let others = others.map(|(t, s, _)| json!({"text": short(t, 200), "state": word(*s), "elsewhere": true}));
    let mut all: Vec<Value> = waits
        .iter()
        .map(|(w, j)| json!({"text": w, "job": j.map(|j| &j.id), "ask": j.and_then(|j| j.ask), "state": "waiting"}))
        .collect();
    if only_waits {
        all.extend(others);
        let title = match all.len() {
            0 => "Nothing waits for you.".to_string(),
            1 => "One thing waits for you:".to_string(),
            n => format!("{n} things wait for you:"),
        };
        return rows(key, &title, all);
    }
    if work.turn {
        all.push(json!({"text": "The agent's answer in the chat", "state": "running", "turn": true}));
    }
    all.extend(jobs.iter().filter(|j| j.state != State::Waiting).map(row_of));
    all.extend(others);
    let title = match (all.len(), waits.len()) {
        (0, _) => "Nothing is at work.".to_string(),
        (n, 0) => format!("{n} at work:"),
        (n, w) => format!("{n} at work, {w} of them waiting for you:"),
    };
    rows(key, &title, all)
}

/// Stop: the one thing named (or the only one there is) is stopped at once, unless it changes files or is a schedule's
/// run. What is left half done by a stop is the person's to choose, so that is offered as a row with its Stop, as is
/// everything where more than one could be meant. The job to stop, if any.
fn stops(key: &str, named: &str, work: &Work, jobs: &[Job]) -> (Value, Option<String>) {
    let meant: Vec<&Job> =
        jobs.iter().filter(|j| may_stop(j) && (named.is_empty() || words::names(named, &j.title))).collect();
    let turn = work.turn && named.is_empty();
    if let ([one], false) = (&meant[..], turn)
        && one.kind != Kind::Schedule
        && !one.scope.edits
    {
        return (rows(key, &format!("Stopping {}.", short(&one.title, 200)), Vec::new()), Some(one.id.clone()));
    }
    let mut all: Vec<Value> = Vec::new();
    if turn {
        all.push(json!({"text": "The agent's answer in the chat", "state": "running", "turn": true}));
    }
    all.extend(meant.iter().map(|j| row_of(j)));
    let title = match (all.is_empty(), named.is_empty()) {
        (true, true) => "Nothing is at work.".to_string(),
        (true, false) => format!(
            "Nothing at work is called \"{}\". To ask the model about it, end the line with a question mark.",
            short(named, MOST_TITLE)
        ),
        (false, _) => "Which one? Press its Stop:".to_string(),
    };
    (rows(key, &title, all), None)
}

fn reminder_row(r: &reminders::Reminder) -> Value {
    let at = chrono::DateTime::from_timestamp_millis(r.at).map(|t| t.with_timezone(&chrono::Local).naive_local());
    let when = at.map(|at| words::said(at, chrono::Local::now().naive_local())).unwrap_or_default();
    json!({"text": format!("{} ({when})", r.text), "reminder": r.id})
}

/// `pet_remind`: one kept, after the person saw its time, or one taken out.
fn remind(data: &Path, m: &Value) -> Value {
    let key = m["key"].as_str().unwrap_or_default();
    let done = match m["remove"].as_str() {
        Some(id) => reminders::remove(data, id).map(|had| match had {
            Some(r) => format!("Removed: {}", short(&r.text, 200)),
            None => "That reminder is no longer there.".into(),
        }),
        None => reminders::add(data, m["text"].as_str().unwrap_or(""), m["at"].as_i64().unwrap_or(0), now_ms())
            .map(|r| format!("Kept. {}", reminder_row(&r)["text"].as_str().unwrap_or_default())),
    };
    rows(key, &done.unwrap_or_else(|e| e), Vec::new())
}

pub fn told(t: &reminders::Told) -> Value {
    json!({"type": "pet_reminder", "id": t.one.id, "text": t.one.text, "at": t.one.at,
           "late_min": t.late.map(|l| l.as_secs() / 60)})
}

/// What says it on the desktop: the program and its arguments; none where there is no known way.
pub fn notice(text: &str, late: bool) -> Option<(String, Vec<String>)> {
    let title = if late { "Reminder (late)" } else { "Reminder" };
    ca_core::desktop::command(std::env::consts::OS, title, text)
}

/// Said on the desktop too: the person asked for it, and the window may be behind others or hidden.
async fn on_the_desktop(text: String, late: Option<Duration>) {
    if let Some((program, args)) = notice(&text, late.is_some()) {
        let call = ca_tools::vm::run::Call::new(&program, &[]).args(args);
        let _ = ca_tools::vm::run::exec(&call, Duration::from_secs(10)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide_ext::rule;

    fn job(kind: Kind, own: &str, title: &str, state: State) -> Job {
        Job::new(kind, own, title, state)
    }

    #[test]
    fn every_message_of_it_is_answered_while_a_turn_runs() {
        for (m, _) in Here::MESSAGES {
            assert_eq!(rule(m), Some(Rule::Turn), "{m}");
        }
    }

    #[test]
    fn what_the_session_does_is_followed_from_what_the_faces_are_told() {
        let mut w = Work::default();
        assert!(Work::wants(&json!({"type": "ask", "id": 3}).to_string()));
        assert!(!Work::wants(&json!({"type": "text", "delta": "{\"type\":\"ask\""}).to_string()));
        w.take(&json!({"type": "turn_start"}));
        w.take(&json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls"}));
        // Said again to a face that came back: still one.
        w.take(&json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls"}));
        w.take(&json!({"type": "question", "id": 4, "questions": [{"question": "Which?"}]}));
        assert_eq!(w.asks.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["Allow run_shell? ls", "Which?"]);
        w.take(&json!({"type": "answered", "id": 3, "answer": "yes"}));
        w.take(&json!({"type": "turn_end", "replay": true}));
        assert!(w.turn && w.asks.len() == 1);
        w.take(&json!({"type": "turn_end", "ok": true}));
        assert_eq!(w, Work::default());
    }

    #[test]
    fn what_runs_and_what_waits_are_said_with_the_jobs_to_open_and_to_stop() {
        let mut work = Work::default();
        assert_eq!(said_of("k", false, &work, &[], &[])["title"], "Nothing is at work.");
        assert_eq!(said_of("k", true, &work, &[], &[])["title"], "Nothing waits for you.");
        work.turn = true;
        let mut asks = job(Kind::SubAgent, "s/1", "Fix it", State::Waiting);
        (asks.question, asks.ask) = (Some("Allow edit_file?\nLaya: 1%".into()), Some(7));
        let jobs = [job(Kind::Shell, "1", "npm run dev", State::Running), asks];
        let others = [
            ("Notes".to_string(), live::State::Working, "m".to_string()),
            ("Site".to_string(), live::State::Waiting, "m".to_string()),
        ];
        let v = said_of("k", false, &work, &jobs, &others);
        assert_eq!((&v["key"], &v["title"]), (&json!("k"), &json!("5 at work, 1 of them waiting for you:")));
        let text = |v: &Value| -> Vec<String> {
            v["rows"].as_array().expect("rows").iter().map(|r| r["text"].as_str().unwrap_or("").to_string()).collect()
        };
        assert_eq!(
            text(&v),
            ["Fix it: Allow edit_file?", "The agent's answer in the chat", "npm run dev", "Notes", "Site"]
        );
        assert_eq!((&v["rows"][0]["job"], &v["rows"][0]["ask"]), (&json!("sub-agent:s/1"), &json!(7)));
        assert_eq!((&v["rows"][2]["job"], &v["rows"][2]["stop"]), (&json!("shell:1"), &json!(true)));
        assert_eq!(text(&said_of("k", true, &work, &jobs, &others)), ["Fix it: Allow edit_file?", "Site"]);
    }

    #[test]
    fn stop_stops_the_one_thing_meant_and_asks_where_two_are_or_where_files_change() {
        let idle = Work::default();
        let dev = job(Kind::Shell, "1", "npm run dev", State::Running);
        let test = job(Kind::Shell, "2", "npm test", State::Running);
        let (v, id) = stops("k", "", &idle, std::slice::from_ref(&dev));
        assert_eq!((v["title"].as_str(), id.as_deref()), (Some("Stopping npm run dev."), Some("shell:1")));
        let two = [dev.clone(), test];
        assert_eq!(stops("k", "npm test", &idle, &two).1.as_deref(), Some("shell:2"));
        let (v, id) = stops("k", "npm", &idle, &two);
        assert_eq!((v["rows"].as_array().map(Vec::len), id), (Some(2), None));
        let none = stops("k", "yarn", &idle, &two).0;
        assert!(none["title"].as_str().is_some_and(|t| t.starts_with("Nothing at work is called \"yarn\". To ask")));
        // The chat's own answer is never stopped by a word alone.
        let (v, id) = stops("k", "", &Work { turn: true, ..Default::default() }, &[]);
        assert_eq!((&v["rows"][0]["turn"], id), (&json!(true), None));
        // What changes files, and a schedule's run, are stopped by their button.
        let mut edits = job(Kind::SubAgent, "s/1", "Fix it", State::Running);
        edits.scope.edits = true;
        for j in [edits, job(Kind::Schedule, "n/1", "nightly", State::Running)] {
            let (v, id) = stops("k", "", &idle, &[j]);
            assert_eq!((&v["rows"][0]["stop"], id), (&json!(true), None));
        }
    }

    #[test]
    fn a_question_is_told_the_time_and_what_is_at_work_in_a_kilobyte_at_most() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).and_then(|d| d.and_hms_opt(14, 3, 0)).expect("a time");
        assert_eq!(
            note(now, &Work::default(), &[], &[]),
            "it is 2026-12-25 14:03, Friday. Nothing is at work in this window."
        );
        let jobs: Vec<Job> = (0..40)
            .map(|n| {
                let mut j = job(Kind::Shell, &n.to_string(), &"x".repeat(500), State::Waiting);
                j.question = Some("y".repeat(500));
                j
            })
            .collect();
        let said = note(now, &Work { turn: true, ..Default::default() }, &jobs, &[]);
        assert!(said.chars().count() < 1_300, "{}", said.chars().count());
        assert!(said.contains("the agent's answer in the chat") && said.contains("and 35 more"), "{said}");
    }

    #[test]
    fn a_file_given_is_read_as_text_up_to_its_limit_and_what_is_not_text_is_told_apart() {
        let dir = tempfile::tempdir().expect("dir");
        let at = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).expect("written");
            p
        };
        assert_eq!(read_text(&at("a.txt", b"one\ntwo")).expect("read"), Some(("one\ntwo".into(), false)));
        assert_eq!(read_text(&at("b.bin", b"a\0b")).expect("read"), None);
        assert_eq!(read_text(&at("c.txt", &[b'a', 0xff, b'b'])).expect("read"), None);
        // Cut within a letter of two bytes.
        let long = format!("a{}", "é".repeat(MOST_FILE));
        let (text, cut) = read_text(&at("d.txt", long.as_bytes())).expect("read").expect("text");
        assert!(cut && text.len() == MOST_FILE - 1 && text.ends_with('é'));
    }

    #[test]
    fn what_cannot_go_with_a_question_is_refused_by_name_before_anything_is_sent() {
        let dir = tempfile::tempdir().expect("dir");
        let at = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).expect("written");
            p.display().to_string()
        };
        let png = at("shot.png", b"\x89PNG\r\n\x1a\n and so on");
        let give = |paths: &[String], sent: bool| given(paths, sent);
        let why = |path: &str, sent: bool| give(&[path.to_string()], sent).expect_err("refused");
        let text = at("a.txt", b"one");
        let g = give(&[text.clone(), png.clone()], true).expect("given");
        assert_eq!((g.text.as_str(), g.images.len(), g.pictures), ("<file name=\"a.txt\">\none\n</file>", 1, true));
        assert!(g.images[0].starts_with("data:image/png;base64,"));
        // To a model that takes none, a picture goes by its name.
        let g = give(&[text, png], false).expect("given");
        assert!(g.images.is_empty() && g.pictures);
        assert!(g.text.contains("<file name=\"shot.png\">") && g.text.contains("cannot see pictures"), "{}", g.text);
        assert!(why(&at(".env", b"KEY=1"), true).contains("secrets"));
        assert!(why(&at("a.zip", b"PK\0\x03"), true).contains("neither text nor a picture"));
        assert!(why(&dir.path().display().to_string(), true).contains("is a folder"));
        assert!(why("/nothing/here.txt", true).contains("here.txt could not be read"));
        let long = at("long.txt", "x".repeat(MOST_FILE + 1).as_bytes());
        assert!(give(&[long], true).expect("given").text.contains("only its first 24 KB"));
        assert!(give(&vec!["a".to_string(); MOST_FILES + 1], true).expect_err("many").contains("5 files"));
        // A name that says nothing leads to one that does.
        #[cfg(unix)]
        {
            let link = dir.path().join("notes.txt");
            std::os::unix::fs::symlink(dir.path().join(".env"), &link).expect("a link");
            assert!(why(&link.display().to_string(), true).contains("secrets"));
        }
        assert_eq!(give(&[], false), Ok(Default::default()));
    }

    #[tokio::test]
    async fn a_picture_the_routes_model_refuses_is_looked_at_by_the_sessions_and_named_where_that_refuses_too() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(|r: &wiremock::Request| {
                if String::from_utf8_lossy(&r.body).contains("image_url") {
                    return wiremock::ResponseTemplate::new(500)
                        .set_body_json(json!({"error": {"message": "image input is not supported"}}));
                }
                let event = json!({"choices": [{"delta": {"content": "What does it show?"}, "finish_reason": "stop"}]});
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
            })
            .mount(&server)
            .await;
        let mut gateway = ca_llm::Gateway::new(&server.uri(), ca_core::Secret::new("k"), None).expect("gateway");
        gateway.router = ca_llm::route::Router::parse(&json!({"quick": {"model": "small"}})).expect("routes");
        let (hooks, secrets) = (Default::default(), Default::default());
        let to = To {
            gateway: gateway.clone(),
            own: "qwen",
            model: "small".into(),
            tags: &[],
            hooks: &hooks,
            secrets: &secrets,
        };
        let asked = Asked {
            words: "What is it?".into(),
            images: vec!["data:image/png;base64,AA".into()],
            ..Default::default()
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let named = quick::file("shot.png", ca_agent::pictures::UNSEEN);
        let said = to.ask(&Quick::default(), asked, named, &mut Words(tx)).await.expect("answered");
        assert_eq!(said.text, "What does it show?");
        let notes: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok()).filter(|n| !n.0).map(|n| n.1).collect();
        assert_eq!(
            notes,
            [
                "small refused the pictures: qwen looks at them.",
                "qwen refused the pictures: it is asked again with their names only."
            ]
        );
        let sent = server.received_requests().await.expect("kept");
        let bodies: Vec<Value> = sent.iter().map(|r| r.body_json().expect("json")).collect();
        assert_eq!(bodies.iter().map(|b| &b["model"]).collect::<Vec<_>>(), ["small", "qwen", "qwen"]);
        let last = bodies[2].to_string();
        assert!(last.contains("What is it?") && last.contains("shot.png") && !last.contains("image_url"), "{last}");
        assert!(!gateway.sees_pictures("small").sent() && !gateway.sees_pictures("qwen").sent(), "both are known now");
    }

    #[test]
    fn a_reminder_is_kept_and_removed_with_words_for_the_person() {
        let dir = tempfile::tempdir().expect("dir");
        let v = remind(dir.path(), &json!({"key": "k", "text": "tea", "at": now_ms() + 3_600_000}));
        assert!(v["title"].as_str().is_some_and(|t| t.starts_with("Kept. tea (")), "{v}");
        let id = reminders::list(dir.path())[0].id.clone();
        assert_eq!(remind(dir.path(), &json!({"remove": id}))["title"], "Removed: tea");
        assert!(
            remind(dir.path(), &json!({"text": "tea", "at": 5}))["title"].as_str().expect("why").contains("passed")
        );
    }
}
