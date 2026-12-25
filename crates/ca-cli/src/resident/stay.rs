//! The process that stays itself: everything that happens comes to one loop, which waits.

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use ca_desk::pet::{Asked, Now as Menu, Waits as Row};
use ca_desk::{Desk, Heard, Tray};
use ca_pets::state::{Now, State};
use serde_json::{Value, json};

use super::children::{self, Running, Said, What};
use super::guard::{self, Joins, Verb};
use super::ides::{self, Do, Ide, Up};
use super::page::Person;
use crate::ide_helper::{self, reminders};
use crate::ide_update::auto;
use crate::{ide_pets, ide_places, ide_trust};

/// How long things that ended are kept.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// The PET's own driver, once nothing is at work in it.
    driver: Duration,
    /// The card's process, once the card is hidden.
    card: Duration,
    /// A tray at login, before the card is shown instead.
    tray: Duration,
}

impl Waits {
    fn new() -> Waits {
        // For the tests, which wait for what follows and not for a time.
        if cfg!(debug_assertions) && std::env::var_os("CODE_ARENA_PET_SOON").is_some() {
            let soon = Duration::from_millis(50);
            return Waits { driver: soon, card: soon, tray: soon };
        }
        Waits { driver: Duration::from_secs(30), card: Duration::from_secs(120), tray: Duration::from_secs(15) }
    }
}

/// An answer that never comes keeps the driver no longer than this.
const NO_ANSWER: Duration = Duration::from_secs(600);

/// How long it is from one look for a newer Code Arena to the next.
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The most reminders kept for the card until the person has seen them; the oldest goes.
const MOST_DUE: usize = 20;

/// What happens.
enum Event {
    Word(Verb, BufReader<TcpStream>),
    Join(Joins, BufReader<TcpStream>),
    Up(u64, Up),
    Left(u64),
    Tray(Heard),
    Child(Said),
    Reminder(reminders::Told),
    /// The desktop could not say one.
    Unsaid,
}

/// Runs what says a notice on the desktop: whether it did.
fn on_the_desktop(program: &str, args: Vec<String>) -> bool {
    let mut c = Command::new(program);
    c.args(args).stdin(std::process::Stdio::null());
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    children::quiet(&mut c);
    c.status().is_ok_and(|s| s.success())
}

/// The PET is on, and stays when the IDE closes. The program inside the VS Code extension starts none that stays.
pub fn wanted(settings: &ca_settings::Settings) -> bool {
    !ca_core::inside::vscode()
        && settings.ide("pet.enabled", None) == true
        && settings.ide("pet.background", None) == true
}

/// Runs it on the program's first thread; `login`: started by the desktop, and then the card is shown only where no
/// tray is.
pub fn stay(login: bool) -> i32 {
    let person = Person::here();
    let data = person.paths.data.clone();
    if !wanted(&person.settings()) {
        eprintln!("The PET is off, or closes with the IDE: code-arena pet on.");
        // Started by the desktop for nothing: not again at the next login, until the PET stays again.
        if login {
            crate::pet_cli::off_at_login(&data);
        }
        return 1;
    }
    // One that stayed on from a desktop that is no more is told so, and goes.
    let here = |t: guard::There| t.version == ca_core::VERSION && t.say(Verb::Ping).is_ok();
    if guard::here(&data).is_some_and(here) {
        println!("The PET is here already.");
        return 0;
    }
    // One of another version, or of another desktop, is ending.
    let lock = match guard::lock(&data, Duration::from_secs(5)) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            println!("The PET is here already.");
            return 0;
        }
        Err(e) => {
            eprintln!("The PET cannot stay: {}: {e}", data.display());
            return 1;
        }
    };
    if crate::log::open(&data).is_some() {
        crate::log::on_panic();
    }
    crate::pet_cli::on_again(&data);
    // The terminal it was started from, if any, does not end it when it closes.
    #[cfg(unix)]
    let _ = nix::unistd::setsid();
    let _ = std::env::set_current_dir(&data);
    let code = ca_desk::main(move |desk| {
        let code = match Stay::new(person, desk.clone(), login) {
            Ok((stay, events)) => stay.run(&events),
            Err(e) => {
                crate::log::line(&format!("the PET cannot stay: {e}"));
                1
            }
        };
        desk.end(code);
    });
    // Held to the very end: whoever waits for it finds the program's file free a moment later.
    std::mem::forget(lock);
    code
}

/// The program's file as it was, to see that another took its place.
struct Program {
    path: PathBuf,
    was: Option<(u64, SystemTime)>,
}

impl Program {
    fn new() -> Program {
        let path = crate::own::path().unwrap_or_else(ide_pets::program);
        Program { was: stamp(&path), path }
    }

    /// Another file is there now, whole enough to be run.
    fn replaced(&self) -> bool {
        self.was.is_some() && stamp(&self.path).is_some_and(|now| Some(now) != self.was && now.0 > 0)
    }

    /// It was taken away, and nothing is in its place: a package that was removed runs nothing as it goes.
    fn gone(&self) -> bool {
        self.was.is_some()
            && matches!(std::fs::metadata(&self.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

struct Card {
    run: Running,
    /// Hidden since then.
    hidden: Option<Instant>,
}

struct Question {
    run: Running,
    id: String,
    ask: u64,
    at: Instant,
}

struct Driver {
    run: Running,
    /// It has the tool servers of the settings, which a talk alone does not need.
    work: bool,
    now: Option<Now>,
    /// The keys of what was asked and not answered yet.
    open: BTreeMap<String, Instant>,
    /// The one of them that is the quick chat's question: a newer one takes its place, and it is answered by nothing.
    asked: Option<String>,
    /// When it last did or was asked anything.
    last: Instant,
    jobs: Vec<Value>,
}

impl Driver {
    /// When it goes; none while something is at work in it.
    fn goes(&self, wait: Duration) -> Option<Instant> {
        goes(self.now, self.open.values().max().copied(), self.last, wait)
    }

    fn busy(&self) -> bool {
        self.goes(Duration::ZERO).is_none_or(|at| at > Instant::now())
    }

    /// What `m`, of `kind`, leaves unanswered for now, and what it takes the answer of away.
    fn asks(&mut self, kind: &str, m: &Value) {
        // Its answer has no key.
        let key = if kind == HISTORY { Some(kind) } else { m["key"].as_str() }.map(str::to_string);
        match kind {
            "pet_ask" => {
                if let Some(before) = std::mem::replace(&mut self.asked, key.clone()) {
                    self.open.remove(&before);
                }
            }
            "pet_stop" | "pet_new" => {
                if let Some(it) = self.asked.take_if(|it| kind == "pet_new" || key.as_ref() == Some(it)) {
                    self.open.remove(&it);
                }
                return;
            }
            "agent_task_new" | "attach_pick" | "pet_remind" | HISTORY => {}
            _ => return,
        }
        if let Some(key) = key {
            self.open.insert(key, self.last);
        }
    }
}

/// When a session goes whose work stands as `now`, that was asked something at `asked` which it has not answered, and
/// did anything last at `last`: `wait` after that; none while it works or waits for the person's answer, however long.
fn goes(now: Option<Now>, asked: Option<Instant>, last: Instant, wait: Duration) -> Option<Instant> {
    if now.is_some_and(|n| matches!(n.state, State::Asks | State::Working | State::Thinking)) {
        return None;
    }
    Some(asked.map_or(last + wait, |asked| asked + NO_ANSWER))
}

struct Stay {
    person: Person,
    desk: Desk,
    waits: Waits,
    to: mpsc::Sender<Event>,
    program: Program,
    tray: Option<Tray>,
    seen: bool,
    /// At login: until when a tray is waited for.
    tray_until: Option<Instant>,
    ides: Vec<Ide>,
    next: u64,
    card: Option<Card>,
    /// Why there is no card.
    fault: Option<String>,
    restarted: bool,
    question: Option<Question>,
    driver: Option<Driver>,
    /// The trusted folder an IDE worked in last.
    folder: Option<PathBuf>,
    /// It ends once nothing is at work, and a newer one takes its place when this says so.
    leaves: Option<bool>,
    /// Hidden with no icon to bring it back: it ends once nothing is at work.
    alone: bool,
    /// The person quit it in its card, which asks first while a task of its own is at work: that stops with it.
    quit: bool,
    /// It was told that the person is on another desktop now, and its own was found gone: no question of its own can
    /// be seen there any more.
    moved: bool,
    /// Its program was not there when last looked for: one that is being put in place anew is away for a moment.
    missing: bool,
    /// Whether it starts at login; none where it cannot.
    at_login: Option<bool>,
    /// What the card was told of the work last.
    told: Value,
    /// The reminders whose time came, until the person has said on the card that they saw them.
    due: Vec<Value>,
    /// When it next looks whether the day's update is due.
    looks: Instant,
    /// Wakes the thread that tells them: somebody may have kept another.
    bell: reminders::Bell,
    _open: guard::Open,
}

const FOLDER: &str = "pet.json";

impl Stay {
    fn new(person: Person, desk: Desk, login: bool) -> std::io::Result<(Stay, mpsc::Receiver<Event>)> {
        let (to, events) = mpsc::channel();
        let words = to.clone();
        let open = guard::open(&person.paths.data, move |heard, s| {
            let event = match heard {
                guard::Heard::Word(v) => Event::Word(v, s),
                guard::Heard::Join(j) => Event::Join(j, s),
            };
            words.send(event).map_err(std::io::Error::other)
        })?;
        let folder = std::fs::read(person.paths.data.join(FOLDER))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["folder"].as_str().map(PathBuf::from));
        let waits = Waits::new();
        let reminds = to.clone();
        let bell = reminders::watch(person.paths.data.clone(), move |t| drop(reminds.send(Event::Reminder(t))));
        let mut stay = Stay {
            person,
            desk,
            waits,
            to,
            program: Program::new(),
            tray: None,
            seen: false,
            tray_until: login.then(|| Instant::now() + waits.tray),
            ides: Vec::new(),
            next: 0,
            card: None,
            fault: None,
            restarted: false,
            question: None,
            driver: None,
            folder,
            leaves: None,
            alone: false,
            quit: false,
            moved: false,
            missing: false,
            at_login: None,
            told: Value::Null,
            due: Vec::new(),
            looks: Instant::now(),
            bell,
            _open: open,
        };
        stay.look_at_login();
        stay.make_tray();
        if !login {
            stay.show();
        }
        Ok((stay, events))
    }

    fn run(mut self, events: &mpsc::Receiver<Event>) -> i32 {
        let code = loop {
            if let Some(code) = self.over() {
                break code;
            }
            let event = match self.due() {
                Some(at) => match events.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(e) => Some(e),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break 1,
                },
                None => events.recv().ok(),
            };
            match event {
                Some(Event::Word(Verb::Stop, s)) => {
                    answer(&s, &json!({"ok": true, "version": ca_core::VERSION}));
                    break 0;
                }
                Some(e) => self.take(e),
                None => self.moment(),
            }
            self.say();
        };
        self.end(events);
        code
    }

    /// The next moment at which something is to be done though nothing happens; none at rest.
    fn due(&self) -> Option<Instant> {
        let card = self.card.as_ref().and_then(|c| Some(c.hidden? + self.waits.card));
        let driver = self.driver.as_ref().and_then(|d| d.goes(self.waits.driver));
        [card, driver, self.tray_until, Some(self.looks)].into_iter().flatten().min()
    }

    fn moment(&mut self) {
        let now = Instant::now();
        if self.card.as_ref().is_some_and(|c| c.hidden.is_some_and(|h| h + self.waits.card <= now))
            && let Some(c) = self.card.take()
        {
            c.run.end(Duration::from_secs(5));
        }
        if self.driver.as_ref().and_then(|d| d.goes(self.waits.driver)).is_some_and(|at| at <= now) {
            self.driver = None;
            self.no_driver();
        }
        if self.tray_until.is_some_and(|at| at <= now) {
            self.tray_until = None;
            self.show();
        }
        if self.looks <= now {
            self.looks = now + A_DAY;
            self.keep_up_to_date();
        }
    }

    /// The day's update (`update.auto`) begun when it is due, and what came of it said on the desktop: who never opens
    /// the window is brought up to date too. It is handed over to when the PET is used next, as to any newer one.
    fn keep_up_to_date(&self) {
        let person = self.person.clone();
        std::thread::spawn(move || {
            let data = &person.paths.data;
            let mut unsaid = Vec::new();
            for n in auto::look(&person.settings(), data) {
                let said = ca_core::desktop::command(std::env::consts::OS, "Code Arena", &n.said);
                if said.is_some_and(|(program, args)| on_the_desktop(&program, args)) {
                    continue;
                }
                if !n.left {
                    crate::log::line(&n.said);
                }
                unsaid.push(n);
            }
            // Where the desktop cannot say it, the next face does.
            auto::leave(data, unsaid);
        });
    }

    /// Whether it is to end now, and how.
    fn over(&mut self) -> Option<i32> {
        if self.quit {
            return Some(0);
        }
        let works = self.driver.as_ref().is_some_and(Driver::busy);
        if self.alone && !works {
            return Some(0);
        }
        if let Some(newer) = self.leaves {
            // A question that nobody can be shown is waited for by nobody: its task ends with this.
            let unseen = self.moved && self.asks();
            if works && !unseen {
                return None;
            }
            if newer && let Err(e) = super::start(&self.program.path, !self.shown()) {
                crate::log::line(&format!("the PET's newer program was not started: {e}"));
            }
            return Some(0);
        }
        if works || self.shown() || self.tray.is_some() && self.seen || self.tray_until.is_some() {
            return None;
        }
        // Hidden while the icon was there, and that one is out of sight for now: it comes back with the desktop's.
        if self.fault.is_none() && self.tray.is_some() {
            return None;
        }
        Some(i32::from(self.fault.is_some()))
    }

    fn end(mut self, events: &mpsc::Receiver<Event>) {
        // The icon first: it is what a person sees.
        self.tray = None;
        let grace = Duration::from_secs(5);
        let mut left = 0;
        for run in
            [self.card.take().map(|c| c.run), self.question.take().map(|q| q.run), self.driver.take().map(|d| d.run)]
                .into_iter()
                .flatten()
        {
            run.end(grace);
            left += 1;
        }
        let until = Instant::now() + grace + Duration::from_secs(1);
        while left > 0 {
            match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Event::Child(Said::Ended(..))) => left -= 1,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Word(Verb::Moved, s) => {
                // Not on the caller's word alone: one whose own desktop answers stays, whatever the caller has.
                let goes = self.left_behind() && !super::desk::lives();
                if goes && !std::mem::replace(&mut self.moved, true) {
                    crate::log::line("the person is on another desktop than the PET was started on: it ends");
                    self.leaves.get_or_insert(false);
                }
                let mut said = self.status();
                said["goes"] = json!(goes);
                answer(&s, &said);
            }
            Event::Word(verb, s) => {
                self.bell.ring();
                if verb == Verb::Pet {
                    self.toggle();
                }
                answer(&s, &self.status());
                self.look_for_newer();
            }
            Event::Join(j, s) => self.join(j, s),
            Event::Up(id, up) => self.up(id, up),
            Event::Left(id) => {
                self.ides.retain(|i| i.id != id);
                // The reminders it was there for are this one's to tell from now.
                self.bell.ring();
            }
            Event::Tray(heard) => self.tray(heard),
            Event::Child(Said::Line(what, n, m)) => match what {
                What::Card if self.card.as_ref().is_some_and(|c| c.run.n == n) => self.card_says(&m),
                What::Question if self.question.as_ref().is_some_and(|q| q.run.n == n) => self.answered(&m),
                What::Driver if self.driver.as_ref().is_some_and(|d| d.run.n == n) => self.driver_says(&m),
                _ => {}
            },
            Event::Child(Said::Ended(what, n, code)) => self.ended(what, n, code),
            Event::Reminder(t) => self.reminder(&t),
            // Nobody has seen it: the card comes, without the keys.
            Event::Unsaid if !self.due.is_empty() && !self.shown() && self.fault.is_none() => self.show(),
            Event::Unsaid => {}
        }
    }

    /// A reminder whose time came: said on the desktop, and on the card until the person says they saw it. One that
    /// nothing here can show stays in the log.
    fn reminder(&mut self, t: &reminders::Told) {
        let m = ide_helper::told(t);
        self.to_card(&m);
        self.due.push(m);
        if self.due.len() > MOST_DUE {
            self.due.remove(0);
        }
        let (notice, to) = (ide_helper::notice(&t.one.text, t.late.is_some()), self.to.clone());
        std::thread::spawn(move || {
            let said = notice.is_some_and(|(program, args)| on_the_desktop(&program, args));
            if !said {
                let _ = to.send(Event::Unsaid);
            }
        });
    }

    /// Whether nothing of its own is in sight on the desktop it was started on: a window that is there shows that the
    /// desktop is, and then one who says it is elsewhere is on a second desktop, and this one stays. With none in
    /// sight the desktop is asked itself (`desk::lives`).
    fn left_behind(&self) -> bool {
        self.card.is_none() && self.question.is_none() && self.ides.is_empty()
    }

    /// Its own task waits for the person's answer.
    fn asks(&self) -> bool {
        self.driver.as_ref().and_then(|d| d.now).is_some_and(|n| n.state == State::Asks)
    }

    fn status(&self) -> Value {
        json!({"ok": true, "version": ca_core::VERSION, "pid": std::process::id(),
            "card": match &self.card { Some(c) if c.hidden.is_none() => "shown", Some(_) => "hidden", None => "none" },
            "tray": self.seen, "driver": self.driver.is_some(), "ides": self.ides.len(),
            "state": self.now().state.name(), "count": self.now().count, "why": self.fault})
    }

    // The tray.

    fn make_tray(&mut self) {
        let to = self.to.clone();
        let menu = self.menu();
        self.tray = match self.desk.tray(menu.look(), menu.items(), move |h| drop(to.send(Event::Tray(h)))) {
            Ok(tray) => Some(tray),
            Err(why) => {
                crate::log::line(&format!("the PET has no icon in the tray: {why:?}"));
                None
            }
        };
    }

    fn menu(&self) -> Menu {
        let settings = self.person.settings();
        let (now, own) = (self.now(), self.driver.as_ref().and_then(|d| d.now));
        let asks = |n: Option<Now>| n.is_some_and(|n| n.state == State::Asks);
        let of = |id: String, name: &str| Row { id, text: format!("{name}: a question waits") };
        let mut waits: Vec<Row> =
            self.ides.iter().filter(|i| asks(i.now)).map(|i| of(i.id.to_string(), &i.name())).collect();
        if asks(own) {
            waits.insert(0, of(OWN.into(), "The PET's own task"));
        }
        Menu {
            name: ca_pets::names::line(settings.ide("pet.name", None).as_str().unwrap_or_default(), 40),
            shown: self.shown(),
            waits,
            working: if now.state == State::Working { now.count as usize } else { 0 },
            failed: now.state == State::Failed,
            at_login: self.at_login,
            newer: auto::waiting(&self.person.paths.data),
        }
    }

    fn tray(&mut self, heard: Heard) {
        match heard {
            Heard::Seen(seen) => {
                self.seen = seen;
                if seen {
                    (self.tray_until, self.alone) = (None, false);
                }
            }
            // The desktop's bus is gone for good: the session it belonged to is over, or its icon has no way back.
            Heard::Over => {
                (self.seen, self.tray) = (false, None);
            }
            Heard::Pressed => self.show_or(Asked::Pet),
            Heard::Chosen(id) => {
                if let Some(asked) = ca_desk::pet::asked(&id) {
                    self.show_or(asked);
                }
            }
        }
        self.look_for_newer();
    }

    fn show_or(&mut self, asked: Asked) {
        match asked {
            Asked::Pet => self.toggle(),
            Asked::Waits(id) if id == OWN => self.show(),
            Asked::Waits(id) => self.open_ide(&id),
            Asked::Open => match self.ides.last() {
                Some(ide) => ide.tell(Do::Show),
                None => self.start_ide(),
            },
            Asked::Login => {
                if let Err(e) = crate::pet_login::set(!self.at_login.unwrap_or(false)) {
                    crate::log::line(&format!("the PET's start at login: {e}"));
                }
                self.look_at_login();
            }
            Asked::Quit | Asked::QuitForNewer => {
                // A task at work is not ended by a row pressed by mistake: the card asks.
                if self.driver.as_ref().is_some_and(Driver::busy) {
                    self.show();
                    self.to_card(&json!({"type": "card_asks_quit"}));
                } else {
                    self.leaves = Some(false);
                }
            }
        }
    }

    fn look_at_login(&mut self) {
        self.at_login = crate::pet_login::is_on().ok();
    }

    fn open_ide(&self, id: &str) {
        if let Some(ide) = self.ides.iter().find(|i| i.id.to_string() == id) {
            ide.tell(Do::Show);
        }
    }

    fn start_ide(&self) {
        let mut c = Command::new(&self.program.path);
        c.arg("ide");
        if let Some(f) = self.folder.as_ref().filter(|f| f.is_dir()) {
            c.arg("-C").arg(f).current_dir(f);
        } else if let Some(home) = dirs::home_dir() {
            c.current_dir(home);
        }
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        children::quiet(&mut c);
        match c.spawn() {
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => crate::log::line(&format!("the IDE was not started: {e}")),
        }
    }

    // The IDEs.

    fn join(&mut self, j: Joins, s: BufReader<TcpStream>) {
        if j.version != ca_core::VERSION || j.protocol != guard::PROTOCOL {
            answer(&s, &json!({"ok": false, "why": "version", "version": ca_core::VERSION}));
            // The other one starts its own; this one goes as soon as nothing is at work in it.
            self.leaves = Some(false);
            return;
        }
        let Ok(out) = s.get_ref().try_clone() else { return };
        answer(&s, &json!({"ok": true, "version": ca_core::VERSION}));
        self.next += 1;
        let id = self.next;
        self.ides.push(Ide { id, out, folder: String::new(), now: None });
        self.up(id, Up::Folder(j.folder));
        let to = self.to.clone();
        let _ = s.get_ref().set_read_timeout(None);
        std::thread::spawn(move || {
            let mut s = s;
            while let Ok(line) = guard::line(&mut s, ides::MOST) {
                if line.is_empty() {
                    break;
                }
                match ides::up(&line) {
                    Some(up) => drop(to.send(Event::Up(id, up))),
                    None => crate::log::line("an IDE said what means nothing to the PET: passed over"),
                }
            }
            let _ = to.send(Event::Left(id));
        });
        if self.fault.is_some() && self.card.is_none() {
            // No card can be shown here: the IDE has a window that works.
            if let Some(ide) = self.ides.last() {
                ide.tell(Do::Card);
            }
        }
        self.look_for_newer();
    }

    fn up(&mut self, id: u64, up: Up) {
        match up {
            Up::Now(now) => {
                if let Some(i) = self.ides.iter_mut().find(|i| i.id == id) {
                    i.now = Some(now);
                }
            }
            Up::Folder(folder) => {
                let path = PathBuf::from(&folder);
                if let Some(i) = self.ides.iter_mut().find(|i| i.id == id) {
                    i.folder = folder;
                }
                let data = &self.person.paths.data;
                if self.folder.as_ref() != Some(&path) && ide_trust::trusted(data, &path) {
                    let text = json!({"folder": path.display().to_string()}).to_string();
                    let _ = crate::ide_view_state::replace(&data.join(FOLDER), &text);
                    self.folder = Some(path);
                }
            }
            Up::Settings => {
                if !wanted(&self.person.settings()) {
                    self.leaves = Some(false);
                }
                self.look_at_login();
                self.to_card(&self.person.settings_message());
            }
        }
    }

    // The work.

    fn now(&self) -> Now {
        let own = self.driver.as_ref().and_then(|d| d.now);
        let all: Vec<Now> = self.ides.iter().filter_map(|i| i.now).chain(own).collect();
        ides::all(&all)
    }

    /// What changed, said to the tray and the card.
    fn say(&mut self) {
        if let Some(tray) = &self.tray {
            let menu = self.menu();
            tray.set(menu.look(), menu.items());
        }
        let now = self.now();
        // Asked here, and nobody sees it: the card comes, without the keys.
        if self.asks() && !self.shown() && !self.seen && self.fault.is_none() {
            self.show();
        }
        let told = json!([
            {"type": "pet_now", "state": now.state.name(), "count": now.count, "since": now.since},
            {"type": "card_others", "items": self.ides.iter().map(Ide::row).collect::<Vec<_>>(), "tray": self.seen,
                "raises": !super::desk::wayland()},
        ]);
        if self.card.is_some() && self.told != told {
            told.as_array().into_iter().flatten().for_each(|m| self.to_card(m));
            self.told = told;
        }
    }

    fn look_for_newer(&mut self) {
        if self.leaves.is_none() && self.program.replaced() {
            self.leaves = Some(true);
        } else if self.leaves.is_none() && self.program.gone() {
            // Neither a card nor a session can be started any more. Only on the second look: see `missing`.
            if std::mem::replace(&mut self.missing, true) {
                crate::log::line("Code Arena's program is gone: the PET ends");
                self.leaves = Some(false);
            }
        } else {
            self.missing = false;
        }
    }

    // The card.

    fn shown(&self) -> bool {
        self.card.as_ref().is_some_and(|c| c.hidden.is_none())
    }

    fn to_card(&self, m: &Value) {
        if let Some(c) = &self.card {
            c.run.say(m);
        }
    }

    fn toggle(&mut self) {
        if self.shown() { self.hide() } else { self.show() }
    }

    fn show(&mut self) {
        (self.tray_until, self.alone) = (None, false);
        if let Some(c) = &mut self.card {
            c.hidden = None;
            c.run.say(&self.person.settings_message());
            c.run.say(&json!({"type": "card_show"}));
            return;
        }
        self.restarted = false;
        self.start_card();
    }

    fn hide(&mut self) {
        self.to_card(&json!({"type": "card_hidden"}));
        if let Some(c) = &mut self.card {
            c.hidden = Some(Instant::now());
        }
        // The icon is the way back to it: without one it ends with the card.
        self.alone = !self.seen;
    }

    fn start_card(&mut self) {
        let program = match super::desk::card(&ide_pets::program()) {
            Ok(program) => program,
            Err(why) => return self.no_card(why),
        };
        match self.start(What::Card, program) {
            Ok(run) => {
                (self.card, self.fault) = (Some(Card { run, hidden: None }), None);
                self.told = Value::Null;
            }
            Err(e) => self.no_card(format!("The card could not be started: {e}")),
        }
    }

    fn start(&mut self, what: What, program: Command) -> std::io::Result<Running> {
        self.next += 1;
        let to = self.to.clone();
        children::start(what, self.next, program, move |s| drop(to.send(Event::Child(s))))
    }

    fn no_card(&mut self, why: String) {
        crate::log::line(&why);
        self.fault = Some(why);
        if let Some(ide) = self.ides.last() {
            ide.tell(Do::Card);
        }
    }

    fn ended(&mut self, what: What, n: u64, code: Option<i32>) {
        match what {
            What::Card => {
                let Some(c) = self.card.take_if(|c| c.run.n == n) else { return };
                if code == Some(ca_native::NO_GRAPHICS) {
                    self.no_card("The card cannot be shown: this computer offers no graphics it can draw with.".into());
                } else if c.hidden.is_some() {
                } else if !std::mem::replace(&mut self.restarted, true) {
                    crate::log::line(&format!("the PET's card ended ({code:?}): started once more"));
                    self.start_card();
                } else {
                    self.no_card("The card ended twice by itself.".into());
                }
            }
            What::Question => drop(self.question.take_if(|q| q.run.n == n)),
            What::Driver => {
                if self.driver.take_if(|d| d.run.n == n).is_some() {
                    crate::log::line(&format!("the PET's own session ended by itself ({code:?})"));
                    self.no_driver();
                }
            }
        }
    }

    fn card_says(&mut self, m: &Value) {
        let kind = m["type"].as_str().unwrap_or_default();
        match kind {
            "card_hide" => self.hide(),
            "card_quit" => self.quit = true,
            "card_open" => match m["id"].as_str() {
                Some(id) => self.open_ide(id),
                None => self.show_or(Asked::Open),
            },
            "card_question" => self.ask(m),
            // The person has seen a reminder.
            "card_done" => self.due.retain(|r| r["id"] != m["id"]),
            "place_keep" => ide_places::keep(&self.person.paths.data, m),
            "hello" => {
                self.to_card(&self.person.settings_message());
                if let Some(state) = self.person.answer(m) {
                    self.to_card(&state);
                }
                self.due.iter().for_each(|r| self.to_card(r));
                self.told = Value::Null;
            }
            "state" | "settings" | "themes" | "pets" | "pet_strip" => {
                let (person, m, to) = (self.person.clone(), m.clone(), self.card.as_ref().map(|c| c.run.lines()));
                std::thread::spawn(move || {
                    if let (Some(answer), Some(to)) = (person.answer(&m), to) {
                        let _ = to.send(answer.to_string());
                    }
                });
            }
            // The card has no Allow and no Deny on any system, and on X11 any program can press its keys: what comes
            // from it is no answer.
            "job_answer" => {
                crate::log::line("an answer from the PET's card is not taken: the question's own window asks");
            }
            _ => self.said_to_driver(m),
        }
    }

    // The PET's own session.

    fn said_to_driver(&mut self, m: &Value) {
        let Some(m) = crate::remote_face::for_pet(m) else {
            return crate::log::line("the PET's card said what it may not: passed over");
        };
        let kind = m["type"].as_str().unwrap_or_default().to_string();
        let task = kind == "agent_task_new";
        if task && self.driver.as_ref().is_some_and(|d| !d.work && !d.busy()) {
            self.driver = None;
        }
        if self.driver.is_none() {
            if !task && !matches!(kind.as_str(), "pet_ask" | "pet_new" | "pet_history" | "pet_remind" | "attach_pick") {
                if kind == "jobs" {
                    self.no_driver();
                }
                return;
            }
            if let Err(why) = self.start_driver(task) {
                let reply = if task { "agent_task_new" } else { "pet_said" };
                return self.to_card(&json!({"type": reply, "key": m["key"], "error": why}));
            }
        }
        let Some(d) = &mut self.driver else { return };
        d.last = Instant::now();
        d.asks(&kind, &m);
        d.run.say(&m);
    }

    /// Where its session works: the setting's folder, else the trusted one an IDE had last, else one of its own.
    fn folder(&self) -> Result<PathBuf, String> {
        let data = &self.person.paths.data;
        let set = self.person.settings().ide("pet.folder", None);
        if let Some(set) = set.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let at = match (set.strip_prefix("~/"), dirs::home_dir()) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(set),
            };
            let at = std::fs::canonicalize(&at).map_err(|e| format!("The PET's folder {set} (pet.folder): {e}."))?;
            if !ide_trust::trusted(data, &at) {
                return Err(format!("{set} is not trusted yet: open it in the IDE first."));
            }
            return Ok(at);
        }
        if let Some(at) = self.folder.as_ref().filter(|f| f.is_dir() && ide_trust::trusted(data, f)) {
            return Ok(at.clone());
        }
        let own = self.person.own_folder();
        std::fs::create_dir_all(&own).map_err(|e| format!("{}: {e}", own.display()))?;
        Ok(own)
    }

    fn start_driver(&mut self, work: bool) -> Result<(), String> {
        let folder = self.folder()?;
        let mut c = Command::new(ide_pets::program());
        c.args(["ide", "--stdio", "--client", "pet", "-C"]).arg(&folder).current_dir(&folder);
        let run = self.start(What::Driver, c).map_err(|e| format!("The PET's session could not be started: {e}"))?;
        let can: &[&str] = if work { &["work"] } else { &[] };
        let hello = json!({"client": "pet", "can": can});
        run.say(&crate::remote_face::hello(crate::remote_face::PROTOCOL, ca_core::VERSION, hello));
        // How its work stands is said from here on.
        run.say(&json!({"type": "pets"}));
        run.say(&json!({"type": "jobs"}));
        let (open, last) = (BTreeMap::new(), Instant::now());
        self.driver = Some(Driver { run, work, now: None, open, asked: None, last, jobs: Vec::new() });
        self.to_card(&json!({"type": "card_folder", "folder": ides::name(&folder.display().to_string())}));
        Ok(())
    }

    fn driver_says(&mut self, m: &Value) {
        let Some(d) = &mut self.driver else { return };
        let kind = m["type"].as_str().unwrap_or_default();
        if kind != "alive" {
            d.last = Instant::now();
        }
        if let Some(key) = m["key"].as_str()
            && matches!(kind, "agent_task_new" | "pet_said" | "pet_rows" | "attach_picked")
        {
            d.open.remove(key);
            d.asked.take_if(|it| it == key);
        } else if kind == HISTORY {
            d.open.remove(kind);
        }
        match kind {
            "pet_now" => {
                let of = |k: &str| m[k].as_u64().unwrap_or(0);
                d.now = m["state"].as_str().and_then(State::parse).map(|state| Now {
                    state,
                    count: u32::try_from(of("count")).unwrap_or(u32::MAX),
                    since: of("since"),
                });
                // Which jobs those are.
                d.run.say(&json!({"type": "jobs"}));
                return;
            }
            "jobs" => {
                d.jobs = m["items"].as_array().cloned().unwrap_or_default();
                let there = |q: &Question| d.jobs.iter().any(|j| j["id"] == q.id.as_str() && j["ask"] == q.ask);
                if self.question.as_ref().is_some_and(|q| !there(q)) {
                    self.question = None;
                }
            }
            "remote_refused" => {
                let why = m["error"].as_str().unwrap_or("It could not begin.").to_string();
                let open: Vec<String> = d.open.keys().cloned().collect();
                self.driver = None;
                for key in open {
                    self.to_card(&json!({"type": "agent_task_new", "key": key, "error": why}));
                    self.to_card(&json!({"type": "pet_said", "key": key, "error": why}));
                }
                return;
            }
            "pet_taken" | "pet_words" | "pet_note" | "pet_said" | "pet_rows" | "pet_history" | "agent_task_new"
            | "pet_reminder" | "attach_picked" | "job_answer" | "job_stop" => {}
            // The rest is a window's.
            _ => return,
        }
        self.to_card(m);
    }

    /// Nothing of its own is at work any more.
    fn no_driver(&mut self) {
        self.question = None;
        self.to_card(&json!({"type": "jobs", "items": []}));
    }

    // A question, in a window of its own.

    fn ask(&mut self, m: &Value) {
        let Some(d) = &self.driver else { return };
        let Some(job) = d.jobs.iter().find(|j| j["id"] == m["id"] && j["state"] == "waiting") else { return };
        let (Some(id), Some(ask)) = (job["id"].as_str().map(str::to_string), job["ask"].as_u64()) else { return };
        let shows = json!({"type": "jobs", "items": [job]});
        // Asked for again: its window may lie behind another, and a new one comes in front. Not at a double press.
        if self.question.as_ref().is_some_and(|q| q.id == id && q.ask == ask && q.at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let program = super::desk::question(&ide_pets::program());
        match self.start(What::Question, program) {
            Ok(run) => {
                run.say(&self.person.settings_message());
                run.say(&shows);
                self.question = Some(Question { run, id, ask, at: Instant::now() });
            }
            Err(e) => crate::log::line(&format!("the question's window could not be started: {e}")),
        }
    }

    /// The question's window said yes or no: to the question it was opened for, and that alone.
    fn answered(&mut self, m: &Value) {
        if m["type"] != "question_answer" {
            // What its parts ask as they begin.
            if let Some(answer) = self.person.answer(m)
                && let Some(q) = &self.question
            {
                q.run.say(&answer);
            }
            return;
        }
        let (Some(q), Some(yes)) = (self.question.take(), m["yes"].as_bool()) else { return };
        if let Some(d) = &self.driver {
            let said = if yes { "yes" } else { "no" };
            d.run.say(&json!({"type": "job_answer", "id": q.id, "ask": q.ask, "answer": said}));
        }
    }
}

/// What the quick chat's earlier talk is asked for by, and comes back as.
const HISTORY: &str = "pet_history";

/// What the tray calls the PET's own question.
const OWN: &str = "own";

fn answer(s: &BufReader<TcpStream>, m: &Value) {
    let _ = s.get_ref().write_all(format!("{m}\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_works_or_waits_for_an_answer_stays_and_an_idle_one_goes_after_its_wait() {
        let (last, wait) = (Instant::now(), Duration::from_secs(30));
        let of = |state| Some(Now { state, count: 1, since: 0 });
        // A question may wait for as long as the person reads it: nothing that was asked is open by then.
        for state in [State::Asks, State::Working, State::Thinking] {
            assert_eq!(goes(of(state), None, last, wait), None, "{state:?}");
            assert_eq!(goes(of(state), Some(last), last, wait), None, "{state:?}");
        }
        for state in [State::Idle, State::Done, State::Failed, State::Sleeping] {
            assert_eq!(goes(of(state), None, last, wait), Some(last + wait), "{state:?}");
        }
        assert_eq!(goes(None, None, last, wait), Some(last + wait));
        // Asked and not answered: kept for the answer, but not for ever.
        assert_eq!(goes(None, Some(last), last, wait), Some(last + NO_ANSWER));
    }
}
