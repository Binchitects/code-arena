//! The process phones are answered by (`code-arena phone serve`), and in it the desk: it is told of each phone that
//! signed in, of what it says and of its going ([`Event`]), gives each message to the part that answers it, and says the
//! list's changes by itself. The door (`door.rs`) puts phones before it: `run` is the process, with this desk behind
//! its door.
//!
//! - A right is looked at here once more, by what the phone may do at the moment a message is taken up and again when
//!   its answer is said: the line itself is asked ([`Out::right`]), as the word of a change may still be on its way.
//! - One read after another, on a thread for what waits (the store, files); a phone that asks faster than it is answered
//!   waits at the door. A search runs beside that, one for each phone: the next one ends it.
//! - What waits for Arena, or for a schedule's run, is asked beside the desk ([`Later`]): the desk goes on meanwhile.
//! - The sessions' drivers speak to phones through `follow.rs`. What a followed session says is left out for a line that
//!   is too slow for it, and `behind` is told in its place ([`Behind`]). Neither it nor a change of the list takes the
//!   room that answers have ([`Out::beside`]): a line is ended only when the phone takes not even those.
//! - The store is open only while a phone is here, and the list is looked at every [`LOOKS`] only while one has it.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ca_core::Paths;
use ca_phone::wire::limits;
use ca_phone::wire::names::{self, About, Message, Right, Way};
use ca_session::{Stop, Store};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::door::{self, Came, Sent};
use super::flows;
use super::follow::{Do, Follow, Stand, Tells, Who};
use super::list::{self, Lists, Told, find};
use super::passes::{self, Refused};
use super::threads;
use crate::resident::children::{self, Said, What};
use crate::resident::guard;

mod arena;
#[cfg(debug_assertions)]
mod bare;
mod folders;

pub use arena::ca_numbers;

/// What this computer serves beside the list and the threads, as `phone_welcome.can` says it.
const CAN: &[&str] = &["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"];

/// How often the list is looked at while a phone has it.
const LOOKS: Duration = Duration::from_secs(2);
/// How long a search may take.
const FINDS_FOR: Duration = Duration::from_secs(5);

/// How often what time alone changes is looked at while a session is lent or followed, and how often a slow line is
/// tried again.
const TICKS: Duration = Duration::from_secs(1);
const TRIES: Duration = Duration::from_millis(200);
/// How much a phone may have asked for beside the desk at once.
const BESIDE: usize = 8;
/// How many lines may wait for a program that lends its session, before it is let go as one that hears nothing.
const LENT: usize = 1024;

/// How many of the door's words, and of the desk's, may wait: a phone that asks faster than it is answered waits at the
/// door then.
const WAIT: usize = 16;

/// Whether a driver of the process' own is at work, for who asks from another thread.
static WORKS: AtomicBool = AtomicBool::new(false);

/// Whether the desk is at what a phone asked, or at what follows from it: a chat it begins is known to [`WORKS`] only
/// after the sessions on the computer were read.
static ASKED: AtomicBool = AtomicBool::new(false);

/// The next number of a lender. None has 0.
pub fn number() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// The process: the door, with this desk behind it. Its exit code.
pub fn run() -> i32 {
    #[cfg(debug_assertions)]
    if let Some(code) = bare::run(&crate::app::paths()) {
        flows::over();
        return code;
    }
    let began = Instant::now();
    let code = door::run(move |paths| {
        let (came, comes) = mpsc::channel(WAIT);
        let (event, events) = mpsc::channel(WAIT);
        let (lends, lent) = mpsc::channel(WAIT);
        let desk = tokio::spawn(desk(paths.clone(), events, (lends.clone(), lent), None));
        tokio::spawn(async move {
            if desk.await.is_err_and(|e| e.is_panic()) {
                anew(began);
            }
        });
        tokio::spawn(hands_on(comes, event));
        Arc::new(Served { came, lends })
    });
    flows::over();
    code
}

/// The desk ended by a fault (the log has it): phones would sign in to silence, so the process ends with it and is
/// started anew. This holds the one thread the door runs on, so nobody is answered any more, the new process neither,
/// which would else take this one for alive.
fn anew(began: Instant) -> ! {
    crate::log::line("the desk phones are answered at stopped by a fault: the process ends and is started anew");
    // What it began is stopped and recorded, as at any end of it: no run goes on that nobody waits for.
    flows::over();
    // One that ends at once again and again takes its time over it.
    if began.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(ANEW);
    }
    let program = crate::own::path().unwrap_or_else(crate::ide_pets::program);
    if let Err(e) = door::start(&program) {
        crate::log::line(&format!("the process that answers phones was not started anew: {e}"));
    }
    std::process::exit(1);
}

/// How long one that ended by a fault soon after its start waits before the next.
const ANEW: Duration = Duration::from_secs(5);

/// The desk as the door knows it.
struct Served {
    came: mpsc::Sender<Came>,
    lends: mpsc::Sender<Lends>,
}

impl door::Desk for Served {
    fn can(&self) -> Vec<&'static str> {
        CAN.to_vec()
    }

    fn hears(&self) -> mpsc::Sender<Came> {
        self.came.clone()
    }

    fn lends(&self, house: &door::House, hello: Value, line: BufReader<TcpStream>) {
        if let Err(e) = lender(house, &hello, line, &self.lends) {
            crate::log::line(&format!("a program that lends its session to phones: {e}"));
        }
    }

    // What a newer program in this one's place would cut off.
    fn works(&self) -> bool {
        flows::at_work() || WORKS.load(Ordering::SeqCst)
    }

    fn asked(&self) -> bool {
        ASKED.load(Ordering::SeqCst)
    }
}

/// What the desk is told of those who lend a session, each named by its number.
pub enum Lends {
    In(u64, Tells),
    Said(u64, Value),
    Gone(u64),
}

/// A program that lends its session, for as long as its line stands; on the line's own thread.
fn lender(
    house: &door::House,
    hello: &Value,
    mut line: BufReader<TcpStream>,
    desk: &mpsc::Sender<Lends>,
) -> std::io::Result<()> {
    let mine = super::lend::LINE;
    let mut out = line.get_ref().try_clone()?;
    if hello["lend"] != json!(mine) {
        let text = "Restart that window: it is of an older version.";
        let no = json!({"type": "lend_hello", "ok": false, "lend": mine, "text": text});
        return out.write_all(format!("{no}\n").as_bytes());
    }
    line.get_ref().set_read_timeout(None)?;
    line.get_ref().set_write_timeout(None)?;
    out.write_all(format!("{}\n", json!({"type": "lend_hello", "ok": true, "lend": mine})).as_bytes())?;
    let (to, says) = std::sync::mpsc::sync_channel::<String>(LENT);
    // A thread of its own: a program that reads nothing holds up nobody.
    std::thread::Builder::new().name("phone-lend-out".into()).spawn(move || {
        for m in says {
            if out.write_all(format!("{m}\n").as_bytes()).is_err() {
                break;
            }
        }
        let _ = out.shutdown(std::net::Shutdown::Both);
    })?;
    let (number, ends) = (number(), Ends(line.get_ref().try_clone()?));
    let window = (hello["face"] == "window").then(|| {
        let to = to.clone();
        Window(house, house.window_in(Box::new(move |m| drop(to.try_send(m)))))
    });
    let tells: Tells = Box::new(move |m| {
        // Dropped with this, the line ends.
        let _ends = &ends;
        to.try_send(m.to_string()).is_ok()
    });
    if desk.blocking_send(Lends::In(number, tells)).is_err() {
        return Ok(());
    }
    while let Ok(said) = guard::line(&mut line, limits::LINE_LENT as u64) {
        if said.is_empty() {
            break;
        }
        // A line that is no message is passed over: a newer program may say more.
        if let Ok(m) = serde_json::from_str::<Value>(&said)
            && desk.blocking_send(Lends::Said(number, m)).is_err()
        {
            break;
        }
    }
    drop(window);
    let _ = desk.blocking_send(Lends::Gone(number));
    Ok(())
}

/// A window that is told who asks to be let in, until its line ends.
struct Window<'a>(&'a door::House, u64);

impl Drop for Window<'_> {
    fn drop(&mut self) {
        self.0.window_out(self.1);
    }
}

/// The end of a lender's line, once the desk lets go of it.
struct Ends(TcpStream);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

/// A driver of the process' own, begun: what it says is heard as any lender's.
fn begin(number: u64, c: Command, desk: mpsc::Sender<Lends>) -> std::io::Result<Tells> {
    let run = children::start(What::Driver, number, c, move |said| {
        // From a thread of the child's: it waits while the desk is behind.
        let _ = desk.blocking_send(match said {
            Said::Line(_, n, m) => Lends::Said(n, m),
            Said::Ended(_, n, _) => Lends::Gone(n),
        });
    })?;
    let hello = json!({"client": "phone"});
    run.say(&crate::remote_face::hello(crate::remote_face::PROTOCOL, ca_core::VERSION, hello));
    Ok(Box::new(move |m| {
        run.say(m);
        true
    }))
}

/// What the door says, in its order, as the desk hears it.
async fn hands_on(mut comes: mpsc::Receiver<Came>, desk: mpsc::Sender<Event>) {
    while let Some(came) = comes.recv().await {
        let event = match came {
            Came::In(line, right) => {
                let who = Who {
                    id: line.id.clone(),
                    name: line.name.clone(),
                    yes: line.yes.clone(),
                    nonce: line.nonce,
                    computer: line.computer,
                };
                Event::In(line.number, who, right, Box::new(line))
            }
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

    fn beside(&self, line: Arc<str>) -> bool {
        !matches!(self.put_beside(&line), Sent::Full | Sent::Gone)
    }

    fn room(&self) -> bool {
        door::Line::room(self)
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
    /// The same for what the phone did not ask for: false already where only the room kept for answers is left.
    fn beside(&self, line: Arc<str>) -> bool {
        self.say(line)
    }
    /// Whether [`Out::beside`] would take whatever comes now.
    fn room(&self) -> bool {
        true
    }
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
    /// It signed in as this phone, and may do so much.
    In(u64, Who, Right, Box<dyn Out>),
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
    /// How much it asked for that is not answered yet, beside the desk.
    beside: usize,
    behind: Behind,
    /// The questions that were left out meanwhile, by their ids.
    missed: HashSet<String>,
}

/// Whether what the followed session says still reaches the phone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    No,
    /// There was no room for it: `behind` is told as soon as there is.
    Full,
    /// That was told: nothing more until the phone asks for the session's `state`.
    Told,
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

/// What hears once how something that is done beside the desk ended. Dropped unsaid (a thread that did not begin, a
/// fault there), it hears `unsaid`: the desk counts what it waits for, and would wait for ever.
struct Once<T, F: FnOnce(T)>(Option<(F, T)>);

impl<T, F: FnOnce(T)> Once<T, F> {
    fn new(hears: F, unsaid: T) -> Self {
        Once(Some((hears, unsaid)))
    }

    fn say(mut self, what: T) {
        if let Some((hears, _)) = self.0.take() {
            hears(what);
        }
    }
}

impl<T, F: FnOnce(T)> Drop for Once<T, F> {
    fn drop(&mut self) {
        if let Some((hears, unsaid)) = self.0.take() {
            hears(unsaid);
        }
    }
}

const NOT_DONE: &str = "It could not be done on the computer just now: try it again.";

/// What was asked for beside the desk, done.
enum Later {
    /// The answer to a phone's message; none: it could not be made.
    Answer(u64, Value, Option<Value>),
    /// The answer to a schedule's run, taken or not: whose, its message, whether it was a yes, and the phone's name.
    Ran(u64, Value, bool, String, Result<(), Refused>),
}

struct Desk {
    paths: Paths,
    phones: HashMap<u64, Phone>,
    reader: Option<Reader>,
    found: mpsc::UnboundedSender<Found>,
    later: mpsc::UnboundedSender<Later>,
    lends: mpsc::Sender<Lends>,
    follow: Follow,
    /// The sessions whose schedule's run is being answered.
    answering: HashSet<String>,
    /// Another program for the drivers, in tests.
    program: Option<Vec<String>>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The desk, until nobody can come any more. `lends`: where those who lend a session are heard, and what tells it of
/// them.
pub async fn desk(
    paths: Paths,
    mut events: mpsc::Receiver<Event>,
    (lends, mut lent): (mpsc::Sender<Lends>, mpsc::Receiver<Lends>),
    program: Option<Vec<String>>,
) {
    let (found, mut finds) = mpsc::unbounded_channel();
    let (later, mut done) = mpsc::unbounded_channel();
    let (follow, answering) = (Follow::default(), HashSet::new());
    let mut desk =
        Desk { paths, phones: HashMap::new(), reader: None, found, later, lends, follow, answering, program };
    let every = |t: Duration| {
        let mut i = tokio::time::interval(t);
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        i
    };
    let (mut looks, mut ticks, mut tries) = (every(LOOKS), every(TICKS), every(TRIES));
    loop {
        let listed = desk.phones.values().any(|p| p.list.is_some());
        let full = desk.phones.values().any(|p| p.behind == Behind::Full);
        tokio::select! {
            e = events.recv() => match e {
                Some(e) => {
                    ASKED.store(true, Ordering::SeqCst);
                    desk.heard(e).await;
                }
                None => break,
            },
            Some((phone, m, answer)) = finds.recv() => desk.found(phone, &m, answer).await,
            Some(l) = lent.recv() => desk.lent(l),
            Some(l) = done.recv() => desk.later(l),
            _ = looks.tick(), if listed => desk.changes().await,
            _ = ticks.tick(), if desk.follow.waits() => desk.follow.tick(Instant::now()),
            _ = tries.tick(), if full => desk.behind(),
        }
        // Words that waited for room are begun here.
        ASKED.store(true, Ordering::SeqCst);
        desk.does().await;
        WORKS.store(desk.follow.works(), Ordering::SeqCst);
        ASKED.store(false, Ordering::SeqCst);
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
            Event::In(number, who, right, out) => {
                self.follow.comes(number, who);
                let (behind, missed) = (Behind::No, HashSet::new());
                let phone = Phone { right, out, list: None, finds: None, next: None, beside: 0, behind, missed };
                self.phones.insert(number, phone);
            }
            Event::May(number, right) => {
                let Some(p) = self.phones.get_mut(&number) else { return };
                p.right = right;
                if right < Right::Look {
                    p.list = None;
                    p.stops();
                    self.follow.leaves(number);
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
        self.follow.goes(number);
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
            "phone_follow" => {
                (p.behind, p.missed) = (Behind::No, HashSet::new());
                self.follow.follows(number, &m);
            }
            "phone_leave" => {
                (p.behind, p.missed) = (Behind::No, HashSet::new());
                match self.follow.asked_for(number).map(str::to_string) {
                    Some(session) => {
                        if let Some(m) = self.follow.overtaken(number) {
                            self.tell(number, &m);
                        }
                        self.follow.leaves(number);
                        self.answer(number, &m, Some(json!({"type": "phone_leave", "session": session})));
                    }
                    None => self.refuse(number, &m, "not_followed", "No session is followed."),
                }
            }
            "phone_question" => self.question(number, m).await,
            "phone_answer" => self.answers(number, m),
            "phone_new" => self.new_one(number, m).await,
            "phone_folders" => {
                let paths = self.paths.clone();
                let all = self.read(move |r| logged(folders::listed(&r.store, &paths))).await;
                self.answer(number, &m, all.flatten());
            }
            "phone_log" => {
                let (paths, asked) = (self.paths.clone(), m.clone());
                let log = tokio::task::spawn_blocking(move || flows::log(&paths, &asked)).await;
                self.answer(number, &m, log.ok());
            }
            "phone_flows" | "phone_flow_run" | "phone_flow_stop" | "phone_arena" => self.beside(number, what, m),
            _ if what.about == About::Driver => self.driver(number, what, &m),
            _ => {
                let words = "This Code Arena does not do that for phones yet.";
                self.refuse(number, &m, "not_there_yet", words);
            }
        }
    }

    // The sessions' drivers.

    /// What `follow.rs` said is to be done, in its order.
    async fn does(&mut self) {
        loop {
            let all = self.follow.does();
            if all.is_empty() {
                return;
            }
            for one in all {
                match one {
                    Do::To(line, m) => self.tell(line, &m),
                    Do::Of(line, m) => self.of_followed(line, &m),
                    Do::Open(session) => self.opens(session).await,
                    Do::New(line, m) => self.begins_new(line, m).await,
                }
            }
        }
    }

    fn lent(&mut self, l: Lends) {
        match l {
            Lends::In(n, tells) => self.follow.lends(n, tells),
            Lends::Said(n, m) => {
                #[cfg(debug_assertions)]
                bare::fault(&self.paths, &m);
                self.follow.heard(n, &m);
            }
            Lends::Gone(n) => self.follow.gone(n),
        }
    }

    /// The command of a driver of its own in `folder`.
    fn command(&self, folder: &str) -> Result<Command, String> {
        let mut c = match &self.program {
            Some(p) => Command::new(p.first().map(String::as_str).unwrap_or_default()),
            None => Command::new(crate::own::path().ok_or("This program's own path is not known.")?),
        };
        c.args(self.program.iter().flat_map(|p| p.iter().skip(1)));
        c.args(["ide", "--stdio", "--client", "phone", "-C", folder]).current_dir(folder);
        Ok(c)
    }

    /// A session nobody lends, asked for by a phone.
    async fn opens(&mut self, session: String) {
        let (paths, id) = (self.paths.clone(), session.clone());
        let read = self
            .read(move |r| {
                let Ok(s) = r.store.summary(&id) else { return Some(Err(Stand::Gone)) };
                let folder = s.folder.clone();
                let why = logged(list::only_read(&r.store, &paths, s))?;
                Some(why.map_or(Ok(folder), |why| Err(Stand::Read(why))))
            })
            .await;
        let stand = match read.flatten() {
            None => Stand::Read("The sessions on the computer could not be read just now.".into()),
            Some(Err(stand)) => stand,
            Some(Ok(_)) if self.answering.contains(&session) => {
                Stand::Read("Its schedule's run was answered just now: here it can be read.".into())
            }
            Some(Ok(folder)) => match self.command(&folder) {
                Ok(mut c) => {
                    c.args(["--resume", &session]);
                    Stand::Free(Box::new(c))
                }
                Err(why) => Stand::Read(why),
            },
        };
        let desk = self.lends.clone();
        self.follow.stands(&session, stand, |n, c| begin(n, c, desk));
    }

    async fn new_one(&mut self, number: u64, m: Value) {
        if self.follow.is_new(number, &m) {
            self.begins_new(number, m).await;
        }
    }

    async fn begins_new(&mut self, number: u64, m: Value) {
        let (paths, folder) = (self.paths.clone(), m["folder"].as_str().unwrap_or("").to_string());
        let at = folder.clone();
        let model = self.read(move |r| logged(folders::begins_in(&r.store, &paths, &at))).await.flatten();
        // Looked at here too: words that waited for room are begun later than they were said.
        let right = self.phones.get(&number).map_or(Right::Nobody, Phone::may);
        if right < Right::Work {
            // The answer itself is one for a phone that may work: this one is told why there is none.
            self.refuse(number, &m, "rights", "This phone may not do that any more.");
        }
        let c = match model {
            _ if right < Right::Work => Err("This phone may not do that any more.".into()),
            None => Err("The sessions on the computer could not be read just now.".into()),
            Some(None) => Err("This folder is not trusted on the computer.".into()),
            Some(Some(model)) => self.command(&folder).map(|mut c| {
                // Whatever the person's own mode is: what a phone begins asks.
                c.args(["--mode", "ask"]);
                if let Some(model) = model {
                    c.args(["--model", &model]);
                }
                c
            }),
        };
        let desk = self.lends.clone();
        self.follow.new_one(number, right, &m, c, |n, c| begin(n, c, desk));
    }

    /// A message for the driver of the session that is followed.
    fn driver(&mut self, number: u64, what: &Message, m: &Value) {
        let Some(p) = self.phones.get_mut(&number) else { return };
        let right = p.may();
        if let Err(no) = self.follow.said(number, right, m) {
            return self.tell(number, &no.told(m));
        }
        if what.name == "state" && p.behind != Behind::No {
            p.behind = Behind::No;
            for id in std::mem::take(&mut p.missed) {
                let q = json!({"type": "phone_question", "session": m["session"], "id": id});
                let _ = self.follow.question(number, right, &q);
            }
        }
    }

    async fn question(&mut self, number: u64, m: Value) {
        let (session, id) = (m["session"].as_str().unwrap_or(""), m["id"].as_str().unwrap_or(""));
        if flows::is_question(id) {
            let (paths, session, id) = (self.paths.clone(), session.to_string(), id.to_string());
            let q = tokio::task::spawn_blocking(move || flows::question(&paths, &session, &id)).await;
            return match q {
                Ok(Ok(q)) => self.answer(number, &m, Some(q)),
                Ok(Err(no)) => self.tell(number, &no.told(&m)),
                Err(_) => self.answer(number, &m, None),
            };
        }
        let right = self.phones.get(&number).map_or(Right::Nobody, Phone::may);
        if let Err(no) = self.follow.question(number, right, &m) {
            self.tell(number, &no.told(&m));
        }
    }

    fn answers(&mut self, number: u64, m: Value) {
        let right = self.phones.get(&number).map_or(Right::Nobody, Phone::may);
        let (session, id) = (m["session"].as_str().unwrap_or(""), m["id"].as_str().unwrap_or(""));
        let a = match self.follow.answers(number, &m) {
            Ok(a) => a,
            Err(no) => return self.tell(number, &no.told(&m)),
        };
        if !flows::is_question(id) {
            if let Err(no) = self.follow.answered(number, right, &m, &a) {
                self.tell(number, &no.told(&m));
            }
            return;
        }
        if !self.answering.insert(session.to_string()) {
            return self.refuse(number, &m, "failed", "That run is being answered already: wait a moment.");
        }
        let (paths, later) = (self.paths.clone(), self.later.clone());
        let (session, id) = (session.to_string(), id.to_string());
        let (yes, by) = (a.yes, a.by);
        let said = Once::new(
            move |end| drop(later.send(Later::Ran(number, m, yes, by, end))),
            Err(Refused { why: "failed", text: NOT_DONE.into() }),
        );
        flows::answer(paths, session, id, yes, move |end| said.say(end));
    }

    /// What is done beside the desk: Arena is asked, or a schedule's run waited for.
    fn beside(&mut self, number: u64, what: &Message, m: Value) {
        let Some(p) = self.phones.get_mut(&number) else { return };
        if p.beside >= BESIDE {
            return self.refuse(number, &m, "failed", "Much was asked for already: wait for it first.");
        }
        p.beside += 1;
        let (paths, later) = (self.paths.clone(), self.later.clone());
        let asked = m.clone();
        let said = Once::new(move |a| drop(later.send(Later::Answer(number, m, a))), None);
        let said = move |a: Value| said.say(Some(a));
        match what.name {
            "phone_flows" => drop(tokio::spawn(async move { said(flows::listed(paths).await) })),
            "phone_arena" => drop(tokio::spawn(async move { said(arena::reached(paths).await) })),
            "phone_flow_run" => flows::run(paths, &asked, said),
            _ => drop(tokio::task::spawn_blocking(move || said(flows::stop(&paths, &asked)))),
        }
    }

    fn later(&mut self, l: Later) {
        match l {
            Later::Answer(number, m, a) => {
                if let Some(p) = self.phones.get_mut(&number) {
                    p.beside -= 1;
                }
                match a {
                    Some(a) => self.answer(number, &m, Some(a)),
                    None => self.refuse(number, &m, "failed", NOT_DONE),
                }
            }
            Later::Ran(number, m, yes, by, end) => {
                let session = m["session"].as_str().unwrap_or("").to_string();
                self.answering.remove(&session);
                match end {
                    Ok(()) => {
                        let answer = if yes { "yes" } else { "no" };
                        let told = json!({"type": "answered", "n": m["n"], "session": session, "id": m["id"],
                            "answer": answer, "by": by});
                        self.follow.settled(&session, &told, Some(number));
                    }
                    Err(no) => self.tell(number, &no.told(&m)),
                }
            }
        }
    }

    /// What the followed session says, for a line that has room for it. Where there is none it is left out, and the phone
    /// asks for the session's `state` once it hears that it is behind.
    fn of_followed(&mut self, number: u64, m: &Value) {
        let Some(p) = self.phones.get_mut(&number) else { return };
        let Some(told) = passes::to_phone(p.may(), m) else { return };
        if p.behind == Behind::No {
            if p.out.beside(told.to_string().into()) {
                if m["type"] == "phone_ask" {
                    self.follow.asked(number, &told);
                }
                return;
            }
            p.behind = Behind::Full;
        }
        let id = m["id"].as_str().unwrap_or("");
        match m["type"].as_str() {
            Some("phone_ask") => drop(p.missed.insert(id.into())),
            Some("answered") => drop(p.missed.remove(id)),
            _ => {}
        }
    }

    /// Those that were too slow are told so, as soon as there is room for that.
    fn behind(&mut self) {
        for (number, p) in self.phones.iter_mut().filter(|(_, p)| p.behind == Behind::Full) {
            let Some(session) = self.follow.followed(*number) else {
                p.behind = Behind::No;
                continue;
            };
            let m = json!({"type": "behind", "session": session}).to_string();
            if p.out.say(m.into()) {
                p.behind = Behind::Told;
            }
        }
    }

    // The list.

    async fn list(&mut self, number: u64, m: Value) {
        let (paths, lent) = (self.paths.clone(), self.follow.lent());
        let Some(after) = m["after"].as_str().map(str::to_string) else {
            let read = self
                .read(move |r| {
                    r.lists.lent = lent;
                    r.lists.first(&r.store, &paths, now())
                })
                .await;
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
                r.lists.lent = lent;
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

    /// The changes of the list told to those that have it. One whose line is full of what its session says is told them
    /// with a later look: they are not left out.
    async fn changes(&mut self) {
        let room = self.phones.iter_mut().filter(|(_, p)| p.behind != Behind::Full && p.out.room());
        let all: Vec<(u64, Told)> = room.filter_map(|(n, p)| Some((*n, p.list.take()?))).collect();
        let numbers: Vec<u64> = all.iter().map(|(n, _)| *n).collect();
        let (paths, lent) = (self.paths.clone(), self.follow.lent());
        let read = self
            .read(move |r| {
                r.lists.lent = lent;
                let changed = |(n, mut told): (u64, Told)| {
                    let before = told.clone();
                    let said = logged(r.lists.changes(&r.store, &paths, &mut told, now()));
                    (n, before, told, said.unwrap_or_default())
                };
                all.into_iter().map(changed).collect::<Vec<_>>()
            })
            .await;
        // Lost with a fault in reading them: the next look says the first page's rows anew.
        let lost = |n| (n, Told::default(), Told::default(), Vec::new());
        let read = read.unwrap_or_else(|| numbers.into_iter().map(lost).collect());
        for (number, before, told, said) in read {
            // One that had no room for them after all knows what it knew: a later look holds the list against that, so
            // that a row which went, or one beside the first page that changed, is still told then.
            let all = said.iter().all(|m| self.tells_change(number, m));
            if let Some(p) = self.phones.get_mut(&number) {
                p.list = Some(if all { told } else { before.unsaid(told) });
            }
        }
    }

    /// A change of the list, for a line that has room for it beside its answers. False: it has none. Nobody asked for
    /// this, so nothing is ended for it.
    fn tells_change(&mut self, number: u64, m: &Value) -> bool {
        let Some(p) = self.phones.get_mut(&number) else { return true };
        let Some(told) = passes::to_phone(p.may(), m) else { return true };
        let line = told.to_string();
        if line.len() >= limits::LINE_TO_PHONE {
            crate::log::line(&format!("A change of the list was too long for a phone: {} bytes", line.len()));
            return true;
        }
        p.out.beside(line.into())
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
        let needs =
            a["type"].as_str().and_then(|t| names::find(Way::ComputerToPhone, t)).map_or(Right::Look, |w| w.right);
        if self.phones.get(&number).is_some_and(|p| p.may() < needs) {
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
        if line.len() >= limits::LINE_TO_PHONE {
            // Every part keeps its answers shorter.
            crate::log::line(&format!("An answer to a phone was too long to say: {}, {} bytes", m["type"], line.len()));
            return;
        }
        if !p.out.say(line.into()) {
            p.out.end("full");
            self.gone(number);
        } else if told["type"] == "phone_ask" {
            self.follow.asked(number, &told);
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

    #[test]
    fn what_is_done_beside_the_desk_is_heard_once_though_it_ended_unsaid() {
        let heard = std::sync::Mutex::new(Vec::new());
        Once::new(|end| heard.lock().expect("heard").push(end), "unsaid").say("said");
        drop(Once::new(|end| heard.lock().expect("heard").push(end), "unsaid"));
        // On a thread that ends by a fault before it says anything.
        let (to, from) = std::sync::mpsc::channel();
        let once = Once::new(move |end| to.send(end).unwrap_or(()), "unsaid");
        let fault = std::thread::spawn(move || {
            let _once = once;
            std::panic::resume_unwind(Box::new("a fault for a test"));
        });
        assert!(fault.join().is_err());
        assert_eq!((heard.into_inner().expect("heard"), from.recv()), (vec!["said", "unsaid"], Ok("unsaid")));
    }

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
        lends: mpsc::Sender<Lends>,
    }

    /// A desk with one session, and what tells it things.
    fn tried() -> Tried {
        let home = tempfile::tempdir().expect("temp");
        let paths = Paths::under(home.path());
        let store = crate::overview::store(&paths.data).expect("store");
        let id = store.create("/w", "m", "ask").expect("create");
        store.append(&id, &Words::user("the parser"), true).expect("append");
        let (events, come) = mpsc::channel(16);
        let (lends, lent) = mpsc::channel(16);
        tokio::spawn(desk(paths, come, (lends.clone(), lent), None));
        Tried { _home: home, store, events, lends }
    }

    impl Tried {
        async fn phone(&self, number: u64, room: usize) -> mpsc::Receiver<Value> {
            let (to, from) = mpsc::channel(room);
            self.tell(Event::In(number, Who::default(), Right::Look, Box::new(Line(to)))).await;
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

    /// A line that has room for answers alone: what it is told beside them goes nowhere until there is room.
    struct Slow(Line, Arc<AtomicBool>);

    impl Out for Slow {
        fn say(&self, line: Arc<str>) -> bool {
            self.0.say(line)
        }

        fn beside(&self, line: Arc<str>) -> bool {
            self.room() && self.0.say(line)
        }

        fn room(&self) -> bool {
            self.1.load(Ordering::SeqCst)
        }

        fn end(&self, why: &'static str) {
            self.0.end(why);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_of_the_list_ends_no_line_and_is_told_once_there_is_room() {
        let t = tried();
        let (to, mut phone) = mpsc::channel(16);
        let room = Arc::new(AtomicBool::new(false));
        t.tell(Event::In(1, Who::default(), Right::Look, Box::new(Slow(Line(to), room.clone())))).await;
        t.said(1, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(next(&mut phone).await["n"], 1);
        let id = t.store.create("/w", "m", "ask").expect("create");
        t.store.append(&id, &Words::user("the lexer"), true).expect("append");
        // It has looked at the list since: two answers with a look between them at least.
        tokio::time::sleep(2 * LOOKS).await;
        t.said(1, json!({"type": "phone_find", "words": "lexer", "n": 2})).await;
        assert_eq!(next(&mut phone).await["n"], 2, "the line is up, and nothing came beside");
        room.store(true, Ordering::SeqCst);
        let change = next(&mut phone).await;
        assert_eq!(change["part"], "change");
        assert!(change["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["id"] == json!(id))), "{change}");
    }

    /// A line that seemed to have room and then had none for what was said beside its answers.
    struct Tight(Line, Arc<AtomicBool>);

    impl Out for Tight {
        fn say(&self, line: Arc<str>) -> bool {
            self.0.say(line)
        }

        fn beside(&self, line: Arc<str>) -> bool {
            self.1.load(Ordering::SeqCst) && self.0.say(line)
        }

        fn end(&self, why: &'static str) {
            self.0.end(why);
        }
    }

    /// What a followed session says while its turn runs is not put where an answer would find no room: it is left out,
    /// and the line hears that it is behind in the room that is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_followed_session_says_takes_no_room_that_is_kept_for_answers() {
        let t = tried();
        let (to, mut phone) = mpsc::channel(64);
        let room = Arc::new(AtomicBool::new(true));
        t.tell(Event::In(1, Who::default(), Right::Look, Box::new(Tight(Line(to), room.clone())))).await;
        let (told, mut lender) = mpsc::channel::<Value>(64);
        let lends = |l: Lends| async { assert!(t.lends.send(l).await.is_ok(), "the desk is there") };
        lends(Lends::In(7, Box::new(move |m| told.try_send(m.clone()).is_ok()))).await;
        let has = json!({"type": "lend_session", "session": "s1", "folder": "/w", "title": "T", "mode": "ask",
            "state": "working"});
        lends(Lends::Said(7, has)).await;
        // Until the desk has heard the lender, the session is one that is not there.
        let mut n = 0;
        loop {
            n += 1;
            t.said(1, json!({"type": "phone_follow", "session": "s1", "n": n})).await;
            let answer = loop {
                let m = next(&mut phone).await;
                if m["type"] == "phone_follow" && m["n"] == n {
                    break m;
                }
            };
            if answer["error"].is_null() {
                break;
            }
        }
        let to = loop {
            let m = next(&mut lender).await;
            if m["type"] == "lend_follow" {
                break m["to"].clone();
            }
        };
        let state = json!({"type": "state", "mode": "ask", "running": true, "messages": []});
        lends(Lends::Said(7, json!({"type": "lend", "session": "s1", "m": state, "to": to}))).await;
        let words = |text: &str| json!({"type": "lend", "session": "s1", "m": {"type": "text", "delta": text}});
        lends(Lends::Said(7, words("with room"))).await;
        loop {
            let m = next(&mut phone).await;
            if m["type"] == "text" {
                break;
            }
        }
        room.store(false, Ordering::SeqCst);
        lends(Lends::Said(7, words("with none"))).await;
        assert_eq!(next(&mut phone).await, json!({"type": "behind", "session": "s1"}));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_that_found_no_room_after_all_is_told_later_though_its_row_is_beside_the_first_page() {
        let t = tried();
        let (to, mut phone) = mpsc::channel(64);
        let room = Arc::new(AtomicBool::new(false));
        t.tell(Event::In(1, Who::default(), Right::Look, Box::new(Tight(Line(to), room.clone())))).await;
        let session = |words: &str| {
            let id = t.store.create("/w", "m", "ask").expect("create");
            t.store.append(&id, &Words::user(words), true).expect("append");
            id
        };
        let many = |words: &str| (0..limits::ROWS).for_each(|_| drop(session(words)));
        let old = session("the oldest of them");
        many("newer");
        // The phone has it on the second page.
        t.said(1, json!({"type": "phone_list", "n": 1})).await;
        let first = next(&mut phone).await;
        t.said(1, json!({"type": "phone_list", "n": 2, "after": first["after"]})).await;
        let second = next(&mut phone).await;
        assert!(second["rows"].to_string().contains(&old), "{second}");
        // It changes, and is beside the first page again by the time the line has room.
        t.store.append(&old, &Words::assistant("an answer"), true).expect("append");
        tokio::time::sleep(2 * LOOKS).await;
        many("newest");
        t.said(1, json!({"type": "phone_find", "words": "nothing such", "n": 3})).await;
        assert_eq!(next(&mut phone).await["n"], 3, "the line is up, and nothing came beside");
        room.store(true, Ordering::SeqCst);
        let end = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let change = tokio::time::timeout_at(end, phone.recv()).await.expect("the row is told").expect("up");
            assert_eq!(change["part"], "change", "{change}");
            if change["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["id"] == json!(old))) {
                break;
            }
        }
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
        t.tell(Event::In(1, Who::default(), Right::Look, Box::new(Knows(Line(to), may.clone())))).await;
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
        let Tried { _home, store, events, lends } = t;
        drop(store);
        let away = file.with_extension("away");
        std::fs::rename(&file, &away).expect("moved");
        std::fs::create_dir(&file).expect("in its place");
        let t = Tried { _home, store: Store::in_memory().expect("store"), events, lends };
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
