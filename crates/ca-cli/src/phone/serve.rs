//! The process phones are answered by (`code-arena phone serve`), and in it the desk: it is told of each phone that
//! signed in, of what it says and of its going ([`Event`]), gives each message to the part that answers it, and says the
//! list's changes by itself. The door (`door.rs`) puts phones before it: `run` is the process, with this desk behind
//! its door.
//!
//! - A right is looked at here once more, by what the phone may do at the moment a message is taken up and again when
//!   its answer is said: the line itself is asked ([`Out::right`]), as the word of a change may still be on its way.
//! - One read after another, on a thread for what waits (the store, files); a phone that asks faster than it is answered
//!   waits at the door. A search runs beside that, one for each phone: the next one ends it.
//! - The store is open only while a phone is here, and the list is looked at every [`LOOKS`] only while one has it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use ca_core::Paths;
use ca_phone::wire::limits::LINE_TO_PHONE;
use ca_phone::wire::names::{Message, Right};
use ca_session::{Stop, Store};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::door::{self, Came, Sent};
use super::list::{self, Lists, Told, find};
use super::passes::{self, Refused};
use super::threads;

#[cfg(debug_assertions)]
mod bare;

/// What this computer serves beside the list and the threads, as `phone_welcome.can` says it: a word is added with the
/// part that does it.
pub const CAN: &[&str] = &["find"];

/// How often the list is looked at while a phone has it.
const LOOKS: Duration = Duration::from_secs(2);
/// How long a search may take.
const FINDS_FOR: Duration = Duration::from_secs(5);

/// How many of the door's words, and of the desk's, may wait: a phone that asks faster than it is answered waits at the
/// door then.
const WAIT: usize = 16;

/// The process: the door, with this desk behind it. Its exit code.
pub fn run() -> i32 {
    #[cfg(debug_assertions)]
    if let Some(code) = bare::run(&crate::app::paths()) {
        return code;
    }
    door::run(|paths| {
        let (came, comes) = mpsc::channel(WAIT);
        let (event, events) = mpsc::channel(WAIT);
        tokio::spawn(desk(paths.clone(), events));
        tokio::spawn(hands_on(comes, event));
        Arc::new(Behind(came))
    })
}

/// The desk as the door knows it.
struct Behind(mpsc::Sender<Came>);

impl door::Desk for Behind {
    fn can(&self) -> Vec<&'static str> {
        CAN.to_vec()
    }

    fn hears(&self) -> mpsc::Sender<Came> {
        self.0.clone()
    }

    // No session is lent yet (`follow.rs`): a program that offers one is told so and let go.
    fn lends(&self, _: Value, line: std::io::BufReader<std::net::TcpStream>) {
        let no = json!({"type": "lend_hello", "ok": false, "lend": super::lend::LINE,
            "text": "This Code Arena takes no session for phones yet."});
        let _ = std::io::Write::write_all(&mut line.get_ref(), format!("{no}\n").as_bytes());
    }

    // Nothing is begun here that a newer program in this one's place would cut off: the desk only reads.
    fn works(&self) -> bool {
        false
    }
}

/// What the door says, in its order, as the desk hears it.
async fn hands_on(mut comes: mpsc::Receiver<Came>, desk: mpsc::Sender<Event>) {
    while let Some(came) = comes.recv().await {
        let event = match came {
            Came::In(line, right) => Event::In(line.number, right, Box::new(line)),
            Came::May(number, right) => Event::May(number, right),
            Came::Said(number, what, m) => Event::Said(number, what, m),
            Came::Gone(number) => Event::Gone(number),
        };
        if desk.send(event).await.is_err() {
            return;
        }
    }
}

impl Out for door::Line {
    fn say(&self, line: Arc<str>) -> bool {
        // One that has ended takes nothing: the desk lets go of it as of one that is too slow.
        !matches!(self.put(&line), Sent::Full | Sent::Gone)
    }

    fn end(&self, why: &'static str) {
        door::Line::end(self, why);
    }

    fn right(&self) -> Option<Right> {
        Some(door::Line::right(self))
    }
}

/// A phone's line, as far as the desk speaks on it.
pub trait Out: Send + 'static {
    /// Puts a line (without its end) on its way. False: there is no room, as the phone takes them too slowly.
    fn say(&self, line: Arc<str>) -> bool;
    /// Ends the line, `phone_bye` with this `why` the last on it.
    fn end(&self, why: &'static str);
    /// What the phone may do at this moment, where the line itself knows: nothing once it has ended, or the phone was
    /// taken away. None: what the desk was last told ([`Event::May`]) is all there is.
    fn right(&self) -> Option<Right> {
        None
    }
}

/// What the desk is told of a phone. Each is named by its line's number.
pub enum Event {
    /// It signed in, and may do so much.
    In(u64, Right, Box<dyn Out>),
    /// The person changed what it may do.
    May(u64, Right),
    /// It said this, let through by `passes::for_phone`.
    Said(u64, &'static Message, Value),
    Gone(u64),
}

struct Phone {
    right: Right,
    out: Box<dyn Out>,
    /// What it was told of the list; none: it never asked for it.
    list: Option<Told>,
    /// The search that runs for it, and the one it asked for since.
    finds: Option<Finds>,
    next: Option<Value>,
}

struct Finds {
    stop: Arc<Stop>,
    /// Ended for the next one.
    left: bool,
}

/// What is read with: opened when the first thing is asked for, closed with the last phone, as nobody can mend a
/// damaged store while a program has it open.
struct Reader {
    store: Store,
    lists: Lists,
}

/// What a search ended with, for the phone that asked: its message, and the answer.
type Found = (u64, Value, Value);

struct Desk {
    paths: Paths,
    phones: HashMap<u64, Phone>,
    reader: Option<Reader>,
    found: mpsc::UnboundedSender<Found>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The desk, until nobody can come any more.
pub async fn desk(paths: Paths, mut events: mpsc::Receiver<Event>) {
    let (found, mut finds) = mpsc::unbounded_channel();
    let mut desk = Desk { paths, phones: HashMap::new(), reader: None, found };
    let mut looks = tokio::time::interval(LOOKS);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let listed = desk.phones.values().any(|p| p.list.is_some());
        tokio::select! {
            e = events.recv() => match e {
                Some(e) => desk.heard(e).await,
                None => break,
            },
            Some((phone, m, answer)) = finds.recv() => desk.found(phone, &m, answer).await,
            _ = looks.tick(), if listed => desk.changes().await,
        }
    }
    // The last searches end with it.
    for p in desk.phones.values() {
        p.stops();
    }
}

impl Phone {
    /// What it may do now: never more than the desk was told, and no more than its line says at this moment.
    fn may(&self) -> Right {
        self.out.right().map_or(self.right, |now| now.min(self.right))
    }

    fn stops(&self) {
        if let Some(f) = &self.finds {
            f.stop.now();
        }
    }
}

impl Desk {
    async fn heard(&mut self, e: Event) {
        match e {
            Event::In(number, right, out) => {
                self.phones.insert(number, Phone { right, out, list: None, finds: None, next: None });
            }
            Event::May(number, right) => {
                let Some(p) = self.phones.get_mut(&number) else { return };
                p.right = right;
                if right < Right::Look {
                    p.list = None;
                    p.stops();
                }
            }
            Event::Said(number, what, m) => self.said(number, what, m).await,
            Event::Gone(number) => self.gone(number),
        }
    }

    fn gone(&mut self, number: u64) {
        if let Some(p) = self.phones.remove(&number) {
            p.stops();
        }
        if self.phones.is_empty() {
            self.reader = None;
        }
    }

    async fn said(&mut self, number: u64, what: &'static Message, m: Value) {
        let Some(p) = self.phones.get_mut(&number) else { return };
        if p.may() < what.right || what.right == Right::Nobody {
            return self.refuse(
                number,
                &m,
                "rights",
                "This phone may not do that: its rights are given on the computer.",
            );
        }
        match what.name {
            "alive" => {}
            "phone_list" => self.list(number, m).await,
            "phone_thread" => {
                let paths = self.paths.clone();
                let (session, before) = (m["session"].as_str().unwrap_or("").to_string(), m["before"].as_u64());
                let page =
                    self.read(move |r| threads::page(&r.store, &session, before, list::live(&paths, &session))).await;
                self.answer(number, &m, page);
            }
            "phone_find" => {
                match &mut p.finds {
                    Some(f) => {
                        // It is told at once that the one before is over; what it asked in between is not begun.
                        f.left = true;
                        f.stop.now();
                        if let Some(before) = p.next.replace(m) {
                            let words = &before["words"];
                            let a = json!({"type": "phone_find", "words": words, "hits": [], "error": find::OTHER});
                            self.answer(number, &before, Some(a));
                        }
                    }
                    None => self.finds(number, m).await,
                }
            }
            _ => {
                let words = "This Code Arena does not do that for phones yet.";
                self.refuse(number, &m, "not_there_yet", words);
            }
        }
    }

    async fn list(&mut self, number: u64, m: Value) {
        let paths = self.paths.clone();
        let Some(after) = m["after"].as_str().map(str::to_string) else {
            let read = self.read(move |r| r.lists.first(&r.store, &paths, now())).await;
            let (page, told) = unzip(read.and_then(logged));
            if let Some(p) = self.phones.get_mut(&number)
                && told.is_some()
            {
                p.list = told;
            }
            return self.answer(number, &m, page);
        };
        let mut told = self.phones.get_mut(&number).and_then(|p| p.list.take());
        let had = told.is_some();
        let read = self
            .read(move |r| {
                let page = r.lists.next(&r.store, &paths, &after, told.as_mut(), now());
                (page, told)
            })
            .await;
        let (page, told) = unzip(read);
        if let Some(p) = self.phones.get_mut(&number) {
            p.list = told.flatten().or(had.then(Told::default));
        }
        match page.and_then(logged) {
            Some(None) => {
                self.refuse(number, &m, "wrong", "The message is not right: after is not one this computer gave.")
            }
            page => self.answer(number, &m, page.flatten()),
        }
    }

    /// The changes of the list told to those that have it.
    async fn changes(&mut self) {
        let all: Vec<(u64, Told)> = self.phones.iter_mut().filter_map(|(n, p)| Some((*n, p.list.take()?))).collect();
        let numbers: Vec<u64> = all.iter().map(|(n, _)| *n).collect();
        let paths = self.paths.clone();
        let read = self
            .read(move |r| {
                let changed = |(n, mut told): (u64, Told)| {
                    let said = logged(r.lists.changes(&r.store, &paths, &mut told, now()));
                    (n, told, said.unwrap_or_default())
                };
                all.into_iter().map(changed).collect::<Vec<_>>()
            })
            .await;
        // Lost with a fault in reading them: the next look says the first page's rows anew.
        let read = read.unwrap_or_else(|| numbers.into_iter().map(|n| (n, Told::default(), Vec::new())).collect());
        for (number, told, said) in read {
            if let Some(p) = self.phones.get_mut(&number) {
                p.list = Some(told);
            }
            for m in said {
                self.tell(number, &m);
            }
        }
    }

    /// A search begun, on a connection of its own: what stops it stops nothing else.
    async fn finds(&mut self, number: u64, m: Value) {
        let data = self.paths.data.clone();
        let store = tokio::task::spawn_blocking(move || crate::overview::store(&data)).await;
        let Some(store) = store.ok().and_then(|s| s.map_err(|e| crate::log::line(&format!("{e:#}"))).ok()) else {
            return self.answer(number, &m, None);
        };
        let stop = store.stop();
        let Some(p) = self.phones.get_mut(&number) else { return };
        p.finds = Some(Finds { stop: stop.clone(), left: false });
        let (words, after) = (m["words"].as_str().unwrap_or("").to_string(), m["after"].as_str().map(str::to_string));
        let found = self.found.clone();
        tokio::spawn(async move {
            let ends = stop.clone();
            let mut search = tokio::task::spawn_blocking(move || find::find(&store, &words, after.as_deref(), &stop));
            let answer = match tokio::time::timeout(FINDS_FOR, &mut search).await {
                Ok(done) => done,
                Err(_) => {
                    ends.now();
                    search.await
                }
            };
            let _ = found.send((number, m, answer.ok().flatten().unwrap_or_default()));
        });
    }

    async fn found(&mut self, number: u64, m: &Value, mut answer: Value) {
        let Some(p) = self.phones.get_mut(&number) else { return };
        let left = p.finds.take().is_some_and(|f| f.left);
        let (next, right) = (p.next.take(), p.may());
        if answer.is_null() {
            self.refuse(number, m, "wrong", "The message is not right: after is not one this computer gave.");
        } else {
            if left && !answer["error"].is_null() {
                answer["error"] = json!(find::OTHER);
            }
            self.answer(number, m, Some(answer));
        }
        match next {
            Some(next) if right < Right::Look => {
                self.refuse(number, &next, "rights", "This phone may not do that any more.");
            }
            Some(next) => self.finds(number, next).await,
            None => {}
        }
    }

    /// `f` with what is read with, on a thread for what waits. None: the store could not be opened, or there was a fault.
    async fn read<T: Send + 'static>(&mut self, f: impl FnOnce(&mut Reader) -> T + Send + 'static) -> Option<T> {
        let (reader, data) = (self.reader.take(), self.paths.data.clone());
        let done = tokio::task::spawn_blocking(move || {
            let mut reader = match reader {
                Some(r) => r,
                None => match crate::overview::store(&data) {
                    Ok(store) => Reader { store, lists: Lists::default() },
                    Err(e) => {
                        crate::log::line(&format!("The sessions could not be read for a phone: {e:#}"));
                        return None;
                    }
                },
            };
            let answer = f(&mut reader);
            Some((reader, answer))
        });
        let (reader, answer) = done.await.ok().flatten()?;
        self.reader = Some(reader);
        Some(answer)
    }

    /// The answer to `m`, with its number; none: it could not be made.
    fn answer(&mut self, number: u64, m: &Value, answer: Option<Value>) {
        let Some(mut a) = answer else {
            return self.refuse(number, m, "failed", "The sessions on the computer could not be read just now.");
        };
        a["n"] = m["n"].clone();
        if self.phones.get(&number).is_some_and(|p| p.may() < Right::Look) {
            // Taken away while it was read.
            return self.refuse(number, m, "rights", "This phone may not do that any more.");
        }
        self.tell(number, &a);
    }

    fn refuse(&mut self, number: u64, m: &Value, why: &'static str, text: &str) {
        self.tell(number, &Refused { why, text: text.into() }.told(m));
    }

    /// Whatever goes to a phone goes through here: made anew by the protocol's lists and by its right.
    fn tell(&mut self, number: u64, m: &Value) {
        let Some(p) = self.phones.get(&number) else { return };
        let Some(told) = passes::to_phone(p.may(), m) else { return };
        let line = told.to_string();
        if line.len() >= LINE_TO_PHONE {
            // Every part keeps its answers shorter.
            crate::log::line(&format!("An answer to a phone was too long to say: {}, {} bytes", m["type"], line.len()));
            return;
        }
        if !p.out.say(line.into()) {
            p.out.end("full");
            self.gone(number);
        }
    }
}

/// What was read, or nothing, with the reason in the log.
fn logged<T>(read: ca_session::Result<T>) -> Option<T> {
    read.map_err(|e| crate::log::line(&format!("The sessions could not be read for a phone: {e}"))).ok()
}

fn unzip<A, B>(both: Option<(A, B)>) -> (Option<A>, Option<B>) {
    both.map_or((None, None), |(a, b)| (Some(a), Some(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message as Words;

    /// A line that has room for so many, and what came on it; the reason it was ended with.
    struct Line(mpsc::Sender<Value>);

    impl Out for Line {
        fn say(&self, line: Arc<str>) -> bool {
            self.0.try_send(serde_json::from_str(&line).expect("json")).is_ok()
        }

        fn end(&self, why: &'static str) {
            let to = self.0.clone();
            tokio::spawn(async move { to.send(json!(why)).await });
        }
    }

    struct Tried {
        _home: tempfile::TempDir,
        store: Store,
        events: mpsc::Sender<Event>,
    }

    /// A desk with one session, and what tells it things.
    fn tried() -> Tried {
        let home = tempfile::tempdir().expect("temp");
        let paths = Paths::under(home.path());
        let store = crate::overview::store(&paths.data).expect("store");
        let id = store.create("/w", "m", "ask").expect("create");
        store.append(&id, &Words::user("the parser"), true).expect("append");
        let (events, come) = mpsc::channel(16);
        tokio::spawn(desk(paths, come));
        Tried { _home: home, store, events }
    }

    impl Tried {
        async fn phone(&self, number: u64, room: usize) -> mpsc::Receiver<Value> {
            let (to, from) = mpsc::channel(room);
            self.tell(Event::In(number, Right::Look, Box::new(Line(to)))).await;
            from
        }

        async fn tell(&self, e: Event) {
            assert!(self.events.send(e).await.is_ok(), "the desk is there");
        }

        async fn said(&self, number: u64, m: Value) {
            let (what, m) = passes::for_phone(Right::Work, &m).expect("let through");
            self.tell(Event::Said(number, what, m)).await;
        }
    }

    async fn next(from: &mut mpsc::Receiver<Value>) -> Value {
        let came = tokio::time::timeout(Duration::from_secs(60), from.recv()).await;
        came.expect("in time").expect("the line is up")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_too_slow_for_its_answers_is_let_go_and_the_others_are_not_held_up() {
        let t = tried();
        let (mut slow, mut quick) = (t.phone(1, 1).await, t.phone(2, 16).await);
        for n in 0..3 {
            t.said(1, json!({"type": "phone_list", "n": n})).await;
        }
        t.said(2, json!({"type": "phone_list", "n": 9})).await;
        assert_eq!(next(&mut quick).await["n"], 9);
        assert_eq!(next(&mut slow).await["n"], 0);
        assert_eq!(next(&mut slow).await, "full");
        assert!(slow.recv().await.is_none(), "nothing is said to it any more");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_right_is_looked_at_when_a_thing_is_said_whatever_the_door_let_through() {
        let t = tried();
        let mut phone = t.phone(1, 16).await;
        // More than Look gives, which the door would have refused.
        t.said(1, json!({"type": "phone_folders", "n": 1})).await;
        assert_eq!(next(&mut phone).await["why"], "rights");
        t.tell(Event::May(1, Right::Nobody)).await;
        t.said(1, json!({"type": "phone_list", "n": 2})).await;
        let a = next(&mut phone).await;
        assert_eq!((&a["why"], &a["n"]), (&json!("rights"), &json!(2)));
    }

    /// A line that knows itself what its phone may do, as the door's does.
    struct Knows(Line, Arc<std::sync::Mutex<Right>>);

    impl Out for Knows {
        fn say(&self, line: Arc<str>) -> bool {
            self.0.say(line)
        }

        fn end(&self, why: &'static str) {
            self.0.end(why);
        }

        fn right(&self) -> Option<Right> {
            Some(*self.1.lock().expect("lock"))
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_taken_away_is_told_nothing_more_though_the_word_of_it_is_still_on_its_way() {
        let t = tried();
        let (to, mut phone) = mpsc::channel(16);
        let may = Arc::new(std::sync::Mutex::new(Right::Look));
        t.tell(Event::In(1, Right::Look, Box::new(Knows(Line(to), may.clone())))).await;
        t.said(1, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(next(&mut phone).await["n"], 1);
        // The line knows it; the desk was not told, and what the phone said before is still to be taken up.
        *may.lock().expect("lock") = Right::Nobody;
        t.said(1, json!({"type": "phone_list", "n": 2})).await;
        t.said(1, json!({"type": "phone_find", "words": "parser", "n": 3})).await;
        t.tell(Event::Gone(1)).await;
        // Another phone is answered after all of that was taken up.
        let mut other = t.phone(2, 16).await;
        t.said(2, json!({"type": "phone_list", "n": 9})).await;
        assert_eq!(next(&mut other).await["n"], 9);
        // Its own line would take nothing more; here it is seen that nothing was read for it either.
        let mut refused = 0;
        while let Some(a) = phone.recv().await {
            assert_eq!((&a["type"], &a["why"]), (&json!("phone_refused"), &json!("rights")), "{a}");
            refused += 1;
        }
        assert_eq!(refused, 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_search_on_its_way_finds_nothing_for_a_phone_whose_right_is_taken_away() {
        let t = tried();
        let mut phone = t.phone(1, 16).await;
        for n in 0..2 {
            t.said(1, json!({"type": "phone_find", "words": "parser", "n": n})).await;
        }
        t.tell(Event::May(1, Right::Nobody)).await;
        t.said(1, json!({"type": "phone_list", "n": 9})).await;
        // Whatever comes once the right is known to be gone holds no hit; and each is answered.
        let (mut answered, mut known) = (0, false);
        while answered < 3 {
            let a = next(&mut phone).await;
            assert!(!known || a["why"] == "rights", "{a}");
            known |= a["n"] == 9;
            answered += 1;
        }
        assert!(known);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_search_is_answered_once_and_the_last_one_with_its_hits() {
        let t = tried();
        let mut phone = t.phone(1, 64).await;
        for n in 0..20 {
            t.said(1, json!({"type": "phone_find", "words": "parser", "n": n})).await;
        }
        let mut answered = Vec::new();
        while answered.len() < 20 {
            let a = next(&mut phone).await;
            let n = a["n"].as_u64().expect("its number");
            // One before the last has its hits, or says that another was begun.
            assert!(a["error"].is_null() || n < 19 && a["error"] == find::OTHER, "{a}");
            assert!(a["error"].is_string() || a["hits"].as_array().is_some_and(|h| h.len() == 2), "{a}");
            answered.push(n);
        }
        answered.sort_unstable();
        assert_eq!(answered, (0..20).collect::<Vec<_>>());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_that_cannot_be_read_is_said_and_the_next_answer_tries_again() {
        let t = tried();
        let file = t.store.file().expect("a file");
        let Tried { _home, store, events } = t;
        drop(store);
        let away = file.with_extension("away");
        std::fs::rename(&file, &away).expect("moved");
        std::fs::create_dir(&file).expect("in its place");
        let t = Tried { _home, store: Store::in_memory().expect("store"), events };
        let mut phone = t.phone(1, 16).await;
        for m in ["phone_list", "phone_find"] {
            t.said(1, json!({"type": m, "words": "parser", "n": 1})).await;
            assert_eq!(next(&mut phone).await["why"], "failed", "{m}");
        }
        std::fs::remove_dir(&file).expect("away");
        std::fs::rename(&away, &file).expect("back");
        t.said(1, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!(next(&mut phone).await["rows"].as_array().map(Vec::len), Some(1));
    }
}
