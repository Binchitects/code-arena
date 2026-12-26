//! The sessions of every folder in one list (`code-arena sessions`, the window's All Folders): which work, which wait
//! for the person, which stand idle and which were interrupted, newest first.
//!
//! What runs is told by the programs themselves (`ca_session::live`), the rest by the store: a session whose last turn
//! never said how it ended, with no program that has it open, was interrupted. Nothing of a session is shown but its
//! title. It is read through a connection of its own, so that no running session waits for it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use ca_session::{Cost, Standing, Store, Summary, live};
use serde_json::{Value, json};

/// The most sessions a list holds where nothing else is said, and at all.
pub const SHOWN: usize = 30;
pub const MOST: usize = 1000;
/// The JSON's version: another only when a key is renamed or goes.
const VERSION: u64 = 1;
/// The most characters of a title a line of the terminal shows.
const TITLE: usize = 70;
/// How long after a window was asked for the same session opens no second one: the first says it has it by then.
const OPENING: Duration = Duration::from_secs(10);

/// What a session is worked with, as its record says (`live::set_face`).
pub mod face {
    pub const TERMINAL: &str = "terminal";
    /// A run with nobody at it: `-p`, a schedule's.
    pub const RUN: &str = "run";
    pub const WINDOW: &str = "window";
    /// The native window on another computer, over ssh.
    pub const REMOTE: &str = "remote window";
    /// A session of one that goes on by itself, its window's connection dropped (`remote_hold`).
    pub const HELD: &str = "held window";
    pub const BROWSER: &str = "browser";
    /// A task another agent gave (`code-arena mcp serve`).
    pub const SERVED: &str = "served task";
    /// An editor's extension, or one that starts the agent itself.
    pub const EDITOR: &str = "editor";
    /// The PET's own session (`resident`).
    pub const PET: &str = "pet";
    /// A session a phone opened (`phone.rs`).
    pub const PHONE: &str = "phone";
}

/// Whether the face of this process may be shown the sessions of every folder: the person's own window. A page and an
/// editor are shown their folder's, as before.
pub fn sees_all() -> bool {
    matches!(live::face().as_str(), face::WINDOW | face::REMOTE | face::HELD)
}

/// How a session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum State {
    Working,
    /// It asked the person something and goes on once they answer.
    Waiting,
    Idle,
    /// Its last turn was cut off: the program ended before it did.
    Interrupted,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Waiting => "waiting",
            State::Idle => "idle",
            State::Interrupted => "interrupted",
        }
    }

    pub fn of(name: &str) -> Option<State> {
        [State::Working, State::Waiting, State::Idle, State::Interrupted].into_iter().find(|s| s.name() == name)
    }

    fn words(self) -> &'static str {
        if self == State::Waiting { "waiting for you" } else { self.name() }
    }
}

/// The program that has a session open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub pid: u32,
    /// None for a program from before there were records.
    pub face: Option<String>,
    /// Since when it goes on without its window (milliseconds since 1970), whose connection dropped.
    pub held: Option<i64>,
}

/// A session with how it stands.
#[derive(Debug, Clone)]
pub struct Row {
    pub session: Summary,
    pub state: State,
    /// Since when, where the program that has it open says.
    pub since: Option<i64>,
    pub open: Option<Open>,
    pub cost: Option<Cost>,
    /// How its last turn ended, as it is kept (`ok`, `failed`, `stopped`, `interrupted`, `running` while nothing said).
    pub ended: Option<String>,
}

/// The sessions running programs have open, by their ids; and since when a program goes on without its window, by its
/// process.
#[derive(Default, PartialEq)]
pub struct Running(HashMap<String, live::Live>, HashMap<u32, i64>);

impl Running {
    /// As the records beside the store `sessions.db` of `data` say now.
    pub fn read(data: &Path) -> Running {
        #[allow(unused_mut)]
        let mut r = Running::of(live::read(&live::folder(&data.join("sessions.db"))));
        #[cfg(unix)]
        for l in r.0.values().filter(|l| l.face == face::HELD) {
            if let Some(since) = crate::remote_hold::host::held_since(data, l.pid) {
                r.1.insert(l.pid, chrono::DateTime::<chrono::Utc>::from(since).timestamp_millis());
            }
        }
        r
    }

    /// One open in two programs is as the busier one has it.
    fn of(all: Vec<live::Live>) -> Running {
        let mut by: HashMap<String, live::Live> = HashMap::new();
        for l in all {
            match by.get(&l.session) {
                Some(there) if there.state >= l.state => {}
                _ => drop(by.insert(l.session.clone(), l)),
            }
        }
        Running(by, HashMap::new())
    }

    /// The sessions they have open.
    #[allow(dead_code)]
    pub fn sessions(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// How `s` stands, the store asked for the rest.
    pub fn row(&self, store: &Store, session: Summary) -> ca_session::Result<Row> {
        let standing = store.standing(&session.id, session.turns)?;
        let (state, since, open) = self.stands(&session.id, &standing);
        Ok(Row { session, state, since, open, cost: standing.cost, ended: standing.ended })
    }

    fn stands(&self, id: &str, s: &Standing) -> (State, Option<i64>, Option<Open>) {
        if let Some(l) = self.0.get(id) {
            let state = match l.state {
                live::State::Idle => State::Idle,
                live::State::Working => State::Working,
                live::State::Waiting => State::Waiting,
            };
            let face = Some(l.face.clone()).filter(|f| !f.is_empty());
            return (state, Some(l.since), Some(Open { pid: l.pid, face, held: self.1.get(&l.pid).copied() }));
        }
        let ended = s.ended.as_deref();
        // A program from before there were records: only where its start time tells it from a later one with its id.
        if let Some(p) = s.held.as_deref().and_then(|h| serde_json::from_str::<crate::schedules::Proc>(h).ok())
            && p.start.is_some()
            && p.alive() == Some(true)
        {
            let state = if ended == Some("running") { State::Working } else { State::Idle };
            return (state, None, Some(Open { pid: p.pid, face: None, held: None }));
        }
        let state = if matches!(ended, Some("running" | "interrupted")) { State::Interrupted } else { State::Idle };
        (state, None, None)
    }
}

/// Which sessions to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// This folder's alone.
    pub folder: Option<String>,
    /// Every one of these is in the title or the folder's path, whatever their case.
    pub words: Vec<String>,
    pub state: Option<State>,
    pub limit: usize,
}

impl Filter {
    pub fn words_of(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_lowercase).collect()
    }

    fn names(&self, s: &Summary) -> bool {
        let folder = self.folder.as_ref().is_none_or(|f| *f == s.folder);
        folder
            && (self.words.is_empty() || {
                let text = format!("{}\n{}", s.title.to_lowercase(), s.folder.to_lowercase());
                self.words.iter().all(|w| text.contains(w))
            })
    }
}

/// The sessions a filter finds.
#[derive(Debug, Default)]
pub struct List {
    pub rows: Vec<Row>,
    /// There are more than were asked for.
    pub more: bool,
}

/// The sessions `f` finds, newest first. One a program has open is listed even past the limit: what runs is never
/// hidden by what is newer.
pub fn list(store: &Store, running: &Running, f: &Filter) -> ca_session::Result<List> {
    let mut out = List::default();
    let mut left: HashMap<&str, ()> = running.0.keys().map(|k| (k.as_str(), ())).collect();
    store.newest(f.folder.as_deref(), |s| {
        left.remove(s.id.as_str());
        if !f.names(&s) {
            return Ok(true);
        }
        let row = running.row(store, s)?;
        if f.state.is_some_and(|w| w != row.state) {
            return Ok(true);
        }
        if out.rows.len() >= f.limit && row.open.is_none() {
            out.more = true;
            return Ok(false);
        }
        out.rows.push(row);
        Ok(true)
    })?;
    if out.more {
        let mut older = Vec::new();
        for id in left.into_keys() {
            // One with nothing said in it is not there to be taken up.
            let Ok(s) = store.summary(id) else { continue };
            if s.messages > 0 && f.names(&s) {
                let row = running.row(store, s)?;
                older.extend(Some(row).filter(|r| f.state.is_none_or(|w| w == r.state)));
            }
        }
        older.sort_by_key(|r| std::cmp::Reverse(r.session.updated));
        out.rows.extend(older);
    }
    Ok(out)
}

/// How long ago `then` was, in one part: `now`, `5m`, `3h`, `2d`, `6w`, `1y`.
pub fn age(now: i64, then: i64) -> String {
    let minutes = (now - then).max(0) / 60_000;
    match minutes {
        0 => "now".into(),
        m if m < 60 => format!("{m}m"),
        m if m < 24 * 60 => format!("{}h", m / 60),
        m if m < 14 * 24 * 60 => format!("{}d", m / (24 * 60)),
        m if m < 365 * 24 * 60 => format!("{}w", m / (7 * 24 * 60)),
        m => format!("{}y", m / (365 * 24 * 60)),
    }
}

/// A word as the shell the person types in takes it: bare where it can be.
fn word(s: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,=".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else if cfg!(windows) {
        format!("\"{s}\"")
    } else {
        crate::remote::quote(s)
    }
}

/// The command that takes a session up in a terminal.
pub fn resume_command(s: &Summary) -> String {
    format!("code-arena -C {} --resume {}", word(&shown(&s.folder)), word(&s.id))
}

/// A row as `--json` and the faces have it.
pub fn json_of(r: &Row, now: i64) -> Value {
    let s = &r.session;
    let mut v = json!({
        "id": s.id, "title": s.title, "folder": shown(&s.folder), "model": s.model, "state": r.state.name(),
        "updated": s.updated, "age": age(now, s.updated), "messages": s.messages, "turns": s.turns,
        "resume": resume_command(s),
    });
    if let Some(since) = r.since {
        v["since"] = json!(since);
    }
    if let Some(o) = &r.open {
        v["open"] = json!({"pid": o.pid, "face": o.face});
        if let Some(since) = o.held {
            v["open"]["held_since"] = json!(since);
        }
    }
    if let Some(c) = &r.cost
        && let Some(words) = c.words()
    {
        let by: Vec<Value> = c.by.iter().map(|(c, m)| json!({"currency": c, "amount": m.to_f64()})).collect();
        v["cost"] = json!({"words": words, "by": by, "approx": c.approx, "partial": c.partial});
    }
    v
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The store of `data`, through a connection of its own.
pub fn store(data: &Path) -> anyhow::Result<Store> {
    Store::open(&data.join("sessions.db")).context("the session store")
}

/// What `code-arena sessions` was given.
pub struct Args {
    pub words: Vec<String>,
    pub json: bool,
    pub state: Option<State>,
    pub here: bool,
    pub limit: usize,
    pub open: Option<String>,
    /// The session to end, which goes on without its window.
    pub stop: Option<String>,
    pub cwd: Option<PathBuf>,
}

/// `code-arena sessions --stop ID`: on the host, a session that goes on without its window is ended; on the window's
/// computer, a Stop that has not reached the host is brought there.
fn stop(app: &crate::app::App, id: &str) -> anyhow::Result<i32> {
    if let Some(done) = crate::remote_window::deliver_stop(app, id) {
        println!("{}", done.map_err(anyhow::Error::msg)?);
        return Ok(0);
    }
    #[cfg(unix)]
    {
        crate::remote_hold::host::stop(&app.paths.data, id).map_err(anyhow::Error::msg)?;
        println!("{} has ended. Take it up again: {}", line(id), stopped_command(app, id));
        Ok(0)
    }
    #[cfg(not(unix))]
    {
        let _ = app;
        anyhow::bail!("{}: {}", line(id), crate::remote_hold::NOT_HELD)
    }
}

#[cfg(unix)]
fn stopped_command(app: &crate::app::App, id: &str) -> String {
    let known = store(&app.paths.data).ok().and_then(|s| s.summary(id).ok());
    known.map_or_else(|| format!("code-arena --resume {}", word(id)), |s| line(&resume_command(&s)))
}

pub fn command(app: &crate::app::App, a: &Args) -> anyhow::Result<i32> {
    if let Some(id) = &a.stop {
        return stop(app, id);
    }
    let store = store(&app.paths.data)?;
    let running = Running::read(&app.paths.data);
    if let Some(id) = &a.open {
        let row = running.row(&store, store.summary(id)?)?;
        may_open(&row).map_err(anyhow::Error::msg)?;
        if !cfg!(feature = "native") || !crate::browser_open::seen() {
            println!("{}", line(&resume_command(&row.session)));
            return Ok(0);
        }
        open_window(&row).map_err(anyhow::Error::msg)?;
        println!("A window opens on it, in {}.", line(&shown(&row.session.folder)));
        return Ok(0);
    }
    let cwd = a.cwd.clone().unwrap_or_else(|| PathBuf::from("."));
    let folder = a.here.then(|| crate::stats::folder_key(&cwd.display().to_string()));
    let words = Filter::words_of(&a.words.join(" "));
    let f = Filter { folder, words, state: a.state, limit: a.limit.clamp(1, MOST) };
    let found = list(&store, &running, &f)?;
    if a.json {
        let rows: Vec<Value> = found.rows.iter().map(|r| json_of(r, now())).collect();
        println!("{}", json!({"version": VERSION, "sessions": rows, "more": found.more}));
    } else {
        print!("{}", text_of(&found, now()));
    }
    Ok(0)
}

/// A folder as it is shown, and as a command is given it.
pub fn shown(folder: &str) -> String {
    let path = crate::ide_files::person_path(Path::new(folder));
    if cfg!(windows) { path.replace('\\', "/") } else { path }
}

/// Text of a session's as a line of the terminal shows it: a title is what somebody wrote or pasted, and a folder's name
/// may hold anything, so what a terminal would act on is left out, and a line's end is a space.
fn line(text: &str) -> String {
    crate::forge::visible(&text.replace(['\r', '\n', '\t'], " "))
}

/// The list for a terminal: a line for each, and how one is taken up.
fn text_of(l: &List, now: i64) -> String {
    let Some(first) = l.rows.first() else { return "No sessions found.\n".into() };
    let mut lines = vec![["STATE", "AGE", "COST", "ID", "FOLDER", "TITLE"].map(String::from)];
    for r in &l.rows {
        let s = &r.session;
        let state = match &r.open {
            Some(_) if r.state == State::Idle => "idle, open".to_string(),
            _ => r.state.words().to_string(),
        };
        let title: String = line(&s.title).chars().take(TITLE).collect();
        let cost = r.cost.as_ref().and_then(Cost::words).unwrap_or_else(|| "-".into());
        lines.push([state, age(now, s.updated), line(&cost), line(&s.id), line(&shown(&s.folder)), title]);
    }
    let width = |i: usize| lines.iter().map(|l| l[i].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..5).map(width).collect();
    let mut out = String::new();
    for l in &lines {
        let mut line = String::new();
        for (part, w) in l.iter().zip(&widths) {
            line.push_str(&format!("{part:<w$}  "));
        }
        line.push_str(&l[5]);
        out.push_str(&crate::ui::term(line.trim_end()));
        out.push('\n');
    }
    for r in &l.rows {
        if let Some(since) = r.open.as_ref().and_then(|o| o.held) {
            out.push_str(&crate::ui::term(&held_words(&r.session.id, now, since)));
            out.push('\n');
        }
    }
    if l.more {
        out.push_str("There are more: --limit N lists them, and words given narrow the list.\n");
    }
    let command =
        if l.rows.len() == 1 { resume_command(&first.session) } else { "code-arena -C FOLDER --resume ID".to_string() };
    out.push_str(&format!("Take one up in a terminal: {}\n", crate::ui::term(&line(&command))));
    out
}

/// What is said of a session that goes on without its window, whose connection dropped at `since`.
fn held_words(id: &str, now: i64, since: i64) -> String {
    let ago = match (now - since).max(0) / 60_000 {
        0 => "just now".to_string(),
        m => format!("{} ago", crate::remote_hold::minutes_words(m as u64)),
    };
    let id = line(id);
    format!("{id} goes on by itself: its window's connection dropped {ago}. End it: code-arena sessions --stop {id}")
}

/// Why a session is not opened in another place: a program has it open, which goes on writing it, or its folder went.
/// One that a phone's driver has at rest is let go of there for the program that opens it (`phone/lend/line.rs`).
pub fn may_open(r: &Row) -> Result<(), String> {
    let let_go = |o: &&Open| r.state == State::Idle && o.face.as_deref() == Some(face::PHONE);
    if let Some(o) = r.open.as_ref().filter(|o| !let_go(o)) {
        let by = match o.face.as_deref() {
            Some(face::RUN) => "It is a run at work: it can be opened once the run has ended".to_string(),
            Some(face::SERVED) => "It is a task another agent gave: it can be opened once that has ended".into(),
            Some(face::TERMINAL) => "It is open in a terminal: close it there first".into(),
            Some(face::BROWSER) => "It is open in a browser's page: close it there first".into(),
            Some(face::EDITOR) => "It is open in an editor: close it there first".into(),
            Some(face::PET) => "It is the PET's own: it ends by itself a moment after its work".into(),
            Some(face::PHONE) => "A phone works in it: it can be opened here once its turn has ended".into(),
            Some(face::REMOTE) => "It is open in a window on another computer: close it there first".into(),
            Some(face::HELD) => format!(
                "It goes on by itself since the connection to its window dropped: that window takes it up once it is back, \
                 and code-arena sessions --stop {} ends it",
                line(&r.session.id)
            ),
            Some(face::WINDOW) => "It is open in another window: close it there first".into(),
            _ => "Another Code Arena has it open: close it there first".into(),
        };
        return Err(format!("{by} (process {}, {}).", o.pid, line(&shown(&r.session.folder))));
    }
    if !Path::new(&r.session.folder).is_dir() {
        return Err(format!("Its folder is not there any more: {}.", line(&shown(&r.session.folder))));
    }
    Ok(())
}

/// A native window of its own opened on a session, which [`may_open`] allowed.
pub fn open_window(r: &Row) -> Result<(), String> {
    let exe = crate::own::path().ok_or("This program's own path is not known.")?;
    open_with(&exe, r)
}

fn open_with(exe: &Path, r: &Row) -> Result<(), String> {
    static ASKED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        asked.retain(|(_, at)| at.elapsed() < OPENING);
        if asked.iter().any(|(id, _)| *id == r.session.id) {
            return Err("Its window is being opened.".into());
        }
        asked.push((r.session.id.clone(), Instant::now()));
    }
    let mut child = window_command(exe, &r.session).spawn().map_err(|e| {
        // None is being opened: it may be asked for again at once.
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| *id != r.session.id);
        format!("The window could not be opened: {e}. In a terminal: {}", line(&resume_command(&r.session)))
    })?;
    // Waited for, so that it is not left behind as a process that ended.
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn window_command(exe: &Path, s: &Summary) -> Command {
    let mut c = Command::new(exe);
    c.arg("ide").arg("-C").arg(&s.folder).arg("--resume").arg(&s.id);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // It lives on when this one ends, or its terminal does.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    // CREATE_NO_WINDOW: a console of its own that is never shown.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;

    fn asked(s: &Store, folder: &str, words: &str, ended: Option<&str>) -> String {
        let id = s.create(folder, "m", "ask").expect("create");
        s.append(&id, &Message::user(words), true).expect("append");
        if let Some(e) = ended {
            let mut f = serde_json::Map::new();
            f.insert("ended".into(), json!(e));
            s.merge_details(&id, 0, &f).expect("ended");
        }
        // Sessions are told apart by when they were last worked in, in milliseconds.
        std::thread::sleep(Duration::from_millis(2));
        id
    }

    fn live(session: &str, state: live::State, face: &str) -> live::Live {
        live::Live { session: session.into(), state, since: 1, pid: 42, face: face.into() }
    }

    fn found(l: &List) -> Vec<(&str, State)> {
        l.rows.iter().map(|r| (r.session.title.as_str(), r.state)).collect()
    }

    #[test]
    fn a_session_stands_as_its_program_says_and_one_nobody_runs_was_interrupted_or_is_idle() {
        let s = Store::in_memory().expect("store");
        asked(&s, "/a", "done", Some("ok"));
        asked(&s, "/a", "killed", Some("running"));
        asked(&s, "/a", "seen since", Some("interrupted"));
        let works = asked(&s, "/b", "works", Some("running"));
        let waits = asked(&s, "/b", "waits", Some("running"));
        let open = asked(&s, "/b", "open", Some("interrupted"));
        let running = Running::of(vec![
            live(&works, live::State::Working, face::TERMINAL),
            // Open in two programs: as the busier has it.
            live(&waits, live::State::Waiting, face::WINDOW),
            live(&waits, live::State::Idle, face::TERMINAL),
            live(&open, live::State::Idle, face::WINDOW),
        ]);
        let all = Filter { limit: 9, ..Filter::default() };
        use State::*;
        assert_eq!(
            found(&list(&s, &running, &all).expect("list")),
            [
                ("open", Idle),
                ("waits", Waiting),
                ("works", Working),
                ("seen since", Interrupted),
                ("killed", Interrupted),
                ("done", Idle)
            ]
        );
        let only = |state| found(&list(&s, &running, &Filter { state: Some(state), ..all.clone() }).expect("l")).len();
        assert_eq!([Working, Waiting, Idle, Interrupted].map(only), [1, 1, 2, 2]);
    }

    #[test]
    fn the_program_from_before_there_were_records_is_believed_only_when_it_is_surely_that_one() {
        let s = Store::in_memory().expect("store");
        let id = asked(&s, "/a", "old", Some("running"));
        let state = |held: Value| {
            s.hold(&id, Some(&held.to_string())).expect("hold");
            Running::default().row(&s, s.summary(&id).expect("s")).expect("row").state
        };
        let me = std::process::id();
        // A process with its id that began at another time, or whose start is not known, is another program.
        assert_eq!(state(json!({"pid": me, "start": 1})), State::Interrupted);
        assert_eq!(state(json!({"pid": me})), State::Interrupted);
        assert_eq!(state(serde_json::to_value(crate::schedules::Proc::of(me)).expect("v")), State::Working);
    }

    #[test]
    fn the_list_is_narrowed_by_folder_and_words_and_what_runs_is_listed_past_the_limit() {
        let s = Store::in_memory().expect("store");
        let old = asked(&s, "/work/Shop", "Fix the basket", Some("running"));
        asked(&s, "/work/shop", "Add tests", Some("ok"));
        asked(&s, "/work/site", "Fix the footer", Some("ok"));
        let running = Running::of(vec![live(&old, live::State::Working, face::RUN)]);
        let of = |f: Filter| list(&s, &running, &f).expect("list");
        let words = |w: &str| Filter { words: Filter::words_of(w), limit: 9, ..Filter::default() };
        assert_eq!(found(&of(words("SHOP fix"))), [("Fix the basket", State::Working)]);
        assert_eq!(of(words("fix")).rows.len(), 2);
        assert_eq!(of(Filter { folder: Some("/work/site".into()), limit: 9, ..Filter::default() }).rows.len(), 1);
        let l = of(Filter { limit: 1, ..Filter::default() });
        assert_eq!(found(&l), [("Fix the footer", State::Idle), ("Fix the basket", State::Working)]);
        assert!(l.more);
        assert!(!of(Filter { limit: 3, ..Filter::default() }).more);
        let text = text_of(&l, now());
        assert!(text.contains("working") && text.contains("/work/Shop") && text.contains("--limit"), "{text}");
        assert_eq!(text_of(&List::default(), 0), "No sessions found.\n");
    }

    #[test]
    fn more_is_said_only_when_the_limit_left_one_out() {
        let s = Store::in_memory().expect("store");
        let runs = asked(&s, "/w", "runs", Some("running"));
        asked(&s, "/w", "newer", Some("ok"));
        let running = Running::of(vec![live(&runs, live::State::Working, face::RUN)]);
        let l = list(&s, &running, &Filter { limit: 1, ..Filter::default() }).expect("list");
        assert_eq!((l.rows.len(), l.more), (2, false), "both are listed: {:?}", found(&l));
    }

    #[test]
    fn a_title_or_a_folder_says_nothing_to_the_terminal_and_keeps_to_its_line() {
        let s = Store::in_memory().expect("store");
        asked(&s, "/w/a\u{1b}[2Jb\nworking", "\u{1b}]0;mine\u{7}Fix\r\u{202e}it\tnow", None);
        let l = list(&s, &Running::default(), &Filter { limit: 9, ..Filter::default() }).expect("list");
        let text = text_of(&l, now());
        assert!(!text.contains(['\u{1b}', '\u{7}', '\r', '\u{202e}', '\t']), "{text:?}");
        assert_eq!(text.lines().count(), 3, "{text:?}");
        let e = may_open(&l.rows[0]).expect_err("no such folder");
        assert!(!e.contains(['\u{1b}', '\n']), "{e:?}");
        // A program is given them as they are.
        assert_eq!(json_of(&l.rows[0], now())["folder"], "/w/a\u{1b}[2Jb\nworking");
    }

    #[test]
    fn a_window_that_could_not_be_opened_may_be_asked_for_again_at_once() {
        let s = Store::in_memory().expect("store");
        let d = tempfile::tempdir().expect("temp");
        let id = asked(&s, "/w", "t", None);
        let row = Running::default().row(&s, s.summary(&id).expect("s")).expect("row");
        for _ in 0..2 {
            let e = open_with(&d.path().join("no-such-program"), &row).expect_err("nothing there");
            assert!(e.starts_with("The window could not be opened"), "{e}");
        }
    }

    #[test]
    fn a_session_open_elsewhere_or_whose_folder_went_is_not_opened_and_says_why() {
        let s = Store::in_memory().expect("store");
        let d = tempfile::tempdir().expect("temp");
        let id = asked(&s, &d.path().display().to_string(), "t", None);
        let row = |running: &Running| running.row(&s, s.summary(&id).expect("s")).expect("row");
        assert_eq!(may_open(&row(&Running::default())), Ok(()));
        let e = may_open(&row(&Running::of(vec![live(&id, live::State::Idle, face::TERMINAL)]))).expect_err("open");
        assert!(e.contains("terminal") && e.contains("42"), "{e}");
        // A phone's lets go of it, but never in the middle of its work.
        let phones = |state| may_open(&row(&Running::of(vec![live(&id, state, face::PHONE)])));
        assert_eq!(phones(live::State::Idle), Ok(()));
        for state in [live::State::Working, live::State::Waiting] {
            assert!(phones(state).expect_err("at work").contains("A phone works in it"));
        }
        drop(d);
        assert!(may_open(&row(&Running::default())).expect_err("gone").contains("not there any more"));
    }

    #[test]
    fn a_window_is_started_on_the_sessions_own_folder_and_its_words_are_passed_apart() {
        let s = Summary {
            id: "20261201-1".into(),
            folder: "/w/my shop".into(),
            title: String::new(),
            model: String::new(),
            mode: String::new(),
            created: 0,
            updated: 0,
            messages: 1,
            turns: 1,
        };
        let c = window_command(Path::new("code-arena"), &s);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["ide", "-C", "/w/my shop", "--resume", "20261201-1"]);
        let want = if cfg!(windows) { "\"/w/my shop\"" } else { "'/w/my shop'" };
        assert_eq!(resume_command(&s), format!("code-arena -C {want} --resume 20261201-1"));
    }

    #[test]
    fn an_age_is_said_in_one_part() {
        let m = 60_000;
        let ages = [-5, 59_999, m, 59 * m, 60 * m, 47 * 60 * m, 48 * 60 * m, 14 * 24 * 60 * m, 400 * 24 * 60 * m];
        assert_eq!(ages.map(|a| age(a, 0)), ["now", "now", "1m", "59m", "1h", "1d", "2d", "2w", "1y"]);
    }
}
