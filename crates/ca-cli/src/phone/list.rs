//! The list of the person's work for a phone (`phone_list`): what waits, works or went wrong lately, the work beside the
//! chats that ended today, then every session, newest first; from the store by a connection of its own, the records of
//! what runs (`ca_session::live`), of the sub-agents and Arena runs (`jobs/`) and of the schedules' runs. No session is
//! woken for it and nothing is written. [`find`] is the search (`phone_find`).
//!
//! It is read a page at a time, so thousands of sessions cost no more than those shown; and it is read again only when
//! something of it changed ([`Lists::look`]).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

use ca_core::Paths;
use ca_core::job::{self, Job};
use ca_phone::wire::limits::{PAGE, ROWS};
use ca_phone::wire::names::Way;
use ca_phone::wire::shape;
use ca_session::{Store, Summary};
use serde::Deserialize;
use serde_json::{Value, json};

use super::flows;
use super::follow::Lent;
use crate::overview::{self, Running, State, face};
use crate::schedules::{self, Outcome, Proc, Run};

pub mod find;

const DAY: i64 = 24 * 3600 * 1000;
/// What went wrong is at the top for so long, looked at or not (the phone knows which were): one older is where its time
/// puts it.
const WRONG_FOR: i64 = 7 * DAY;
/// The most of these at the top, so that they never push out what is new.
const WRONG: usize = 30;
const JOBS: usize = 40;
/// The most a message of rows takes on the line, with room for its head.
const ROOM: usize = PAGE - 32 * 1024;

/// The first page as it is now, and the rows that are looked after beside it: a session a program has open, wherever in
/// the list it is.
#[derive(Default)]
pub struct Look {
    /// Another for each look that found something new.
    pub number: u64,
    page: Vec<Value>,
    beside: Vec<Value>,
    /// There is more: asked for with it.
    after: Option<String>,
    /// The sessions a schedule's run on the page runs in: the run's row stands for them.
    covered: HashSet<String>,
    /// The sessions at the page's top, whatever their time: no later page has them again.
    top: HashSet<String>,
}

impl Look {
    fn rows(&self) -> impl Iterator<Item = &Value> {
        self.page.iter().chain(&self.beside)
    }
}

/// What a phone was told of the list since it asked for it.
#[derive(Default, Clone)]
pub struct Told {
    /// Each row's hash as it was last told, on whatever page.
    rows: HashMap<String, u64>,
    /// The rows of the look it was last held against, and that look's number.
    watched: HashSet<String>,
    look: u64,
}

impl Told {
    fn row(&mut self, row: &Value) {
        self.rows.insert(id_of(row).into(), hash_of(row));
    }

    /// What a phone knows when the changes that led to `later` did not reach it: what it knew, held against the list
    /// anew at the next look. The rows of the look it missed are looked after as well, so that one of them that has left
    /// the top by then is still told as it is, or as gone.
    #[must_use]
    pub fn unsaid(mut self, later: Told) -> Told {
        self.watched.extend(later.watched);
        self
    }
}

fn id_of(row: &Value) -> &str {
    row["id"].as_str().unwrap_or("")
}

fn hash_of(row: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    row.to_string().hash(&mut h);
    h.finish()
}

/// What a look depends on: while it is the same, so is the look.
#[derive(PartialEq)]
struct Seen {
    /// The store's number, which another connection's write changes.
    store: i64,
    running: Running,
    jobs: Vec<Value>,
    lent: HashMap<String, Lent>,
    /// Rows leave the top, or say less, as time passes.
    minute: i64,
}

/// Reads the lists; one store open for all of them.
#[derive(Default)]
pub struct Lists {
    last: Option<(Seen, Arc<Look>)>,
    number: u64,
    /// The sessions lent now, as the desk has them.
    pub lent: HashMap<String, Lent>,
}

/// What a row says that the store does not: who has its session open, who lends it, and whether its folder is trusted.
struct Around<'a> {
    running: &'a Running,
    lent: &'a HashMap<String, Lent>,
    data: &'a Path,
    /// Looked up once for each folder.
    trusted: RefCell<HashMap<String, bool>>,
}

impl<'a> Around<'a> {
    fn new(running: &'a Running, lent: &'a HashMap<String, Lent>, paths: &'a Paths) -> Around<'a> {
        Around { running, lent, data: &paths.data, trusted: RefCell::default() }
    }

    fn trusts(&self, folder: &str) -> bool {
        if let Some(it) = self.trusted.borrow().get(folder) {
            return *it;
        }
        let it = crate::ide_trust::trusted(self.data, Path::new(folder));
        self.trusted.borrow_mut().insert(folder.into(), it);
        it
    }
}

type Read<T> = ca_session::Result<T>;

impl Lists {
    /// The first page as it is now. It is read anew only when something of it changed since the last time.
    pub fn look(&mut self, store: &Store, paths: &Paths, now: i64) -> Read<Arc<Look>> {
        let running = Running::read(&paths.data);
        let (jobs, covered) = jobs(paths, now);
        let lent = self.lent.clone();
        let seen = Seen { store: store.version()?, running, jobs, lent, minute: now / 60_000 };
        if let Some((last, look)) = &self.last
            && *last == seen
        {
            return Ok(look.clone());
        }
        self.number += 1;
        let around = Around::new(&seen.running, &seen.lent, paths);
        let look = Arc::new(Look { number: self.number, ..look(store, &around, &seen.jobs, covered, now)? });
        self.last = Some((seen, look.clone()));
        Ok(look)
    }

    /// The answer to `phone_list` without `after`: the list anew.
    pub fn first(&mut self, store: &Store, paths: &Paths, now: i64) -> Read<(Value, Told)> {
        let look = self.look(store, paths, now)?;
        let mut told = Told { look: look.number, ..Told::default() };
        for r in &look.page {
            told.row(r);
        }
        told.watched = look.rows().map(|r| id_of(r).to_string()).collect();
        let m = json!({"type": "phone_list", "part": "first", "rows": look.page, "after": look.after, "at": now});
        Ok((m, told))
    }

    /// The answer to `phone_list{after}`; none for an `after` that no answer of ours gave.
    pub fn next(
        &mut self,
        store: &Store,
        paths: &Paths,
        after: &str,
        told: Option<&mut Told>,
        now: i64,
    ) -> Read<Option<Value>> {
        let Some((updated, id)) = place(after) else { return Ok(None) };
        let look = self.look(store, paths, now)?;
        let running = Running::read(&paths.data);
        let around = Around::new(&running, &self.lent, paths);
        let mut page = Page::default();
        // Who has the list was told of those at the top, or is with its next change.
        let listed = told.is_some();
        store.older(updated, id, |s| {
            if look.covered.contains(&s.id) || listed && look.top.contains(&s.id) {
                return Ok(true);
            }
            let place = place_of(&s);
            Ok(page.takes(row(store, &around, s, now)?, place))
        })?;
        if let Some(told) = told {
            page.rows.iter().for_each(|r| told.row(r));
        }
        let after = page.after();
        Ok(Some(json!({"type": "phone_list", "part": "next", "rows": page.rows, "after": after, "at": now})))
    }

    /// What changed of the list since a phone was told of it: the messages to say, none when nothing did.
    pub fn changes(&mut self, store: &Store, paths: &Paths, told: &mut Told, now: i64) -> Read<Vec<Value>> {
        let look = self.look(store, paths, now)?;
        if look.number == told.look {
            return Ok(Vec::new());
        }
        let here: HashSet<String> = look.rows().map(|r| id_of(r).to_string()).collect();
        let mut rows: Vec<Value> = Vec::new();
        let mut gone: Vec<String> = Vec::new();
        for (at, r) in look.rows().enumerate() {
            let known = told.rows.get(id_of(r));
            // One beside the page is news only to who has it on a page.
            if known.is_some_and(|h| *h != hash_of(r)) || known.is_none() && at < look.page.len() {
                rows.push(r.clone());
            }
        }
        // What is not looked after any more: how it was left.
        let running = Running::read(&paths.data);
        let around = Around::new(&running, &self.lent, paths);
        for id in told.watched.difference(&here).filter(|id| told.rows.contains_key(*id)) {
            let summary = if look.covered.contains(id) { None } else { store.summary(id).ok() };
            match summary.filter(|s| s.messages > 0) {
                Some(s) => {
                    let r = row(store, &around, s, now)?;
                    if told.rows.get(id) != Some(&hash_of(&r)) {
                        rows.push(r);
                    }
                }
                None => gone.push(id.clone()),
            }
        }
        (told.watched, told.look) = (here, look.number);
        told.rows.retain(|id, _| !gone.contains(id));
        rows.iter().for_each(|r| told.row(r));
        let mut out = Vec::new();
        let mut rows = rows.into_iter().peekable();
        while rows.peek().is_some() || !gone.is_empty() {
            let mut page = Page::default();
            while let Some(r) = rows.next_if(|r| page.fits(r)) {
                page.puts(r, String::new());
            }
            let gone: Vec<String> = gone.drain(..gone.len().min(1000)).collect();
            out.push(json!({"type": "phone_list", "part": "change", "rows": page.rows, "gone": gone, "at": now}));
        }
        Ok(out)
    }
}

/// Rows as long as one message holds them.
#[derive(Default)]
struct Page {
    rows: Vec<Value>,
    bytes: usize,
    /// Where the last one of the sessions by their time is.
    last: Option<String>,
    more: bool,
}

impl Page {
    fn fits(&self, row: &Value) -> bool {
        // One alone always does: its fields are cut.
        self.rows.is_empty() || self.rows.len() < ROWS && self.bytes + row.to_string().len() < ROOM
    }

    fn puts(&mut self, row: Value, place: String) {
        self.bytes += row.to_string().len() + 1;
        self.rows.push(row);
        self.last = Some(place);
    }

    /// Whether to go on to the next one: `row` was put in.
    fn takes(&mut self, row: Value, place: String) -> bool {
        self.more = !self.fits(&row);
        if !self.more {
            self.puts(row, place);
        }
        !self.more
    }

    fn after(&self) -> Option<&str> {
        // With none of them on it: from the first one on.
        self.more.then(|| self.last.as_deref().unwrap_or(START))
    }
}

/// Before every session.
const START: &str = "9223372036854775807:-";

fn place_of(s: &Summary) -> String {
    format!("{}:{}", s.updated, s.id)
}

/// The place in the list an `after` names, when it is one.
fn place(after: &str) -> Option<(i64, &str)> {
    let (updated, id) = after.split_once(':')?;
    let digits = !updated.is_empty() && updated.bytes().all(|b| b.is_ascii_digit());
    Some((updated.parse().ok().filter(|_| digits && !id.is_empty())?, id))
}

/// The first page, read anew.
fn look(store: &Store, around: &Around<'_>, jobs: &[Value], covered: HashSet<String>, now: i64) -> Read<Look> {
    let mut have: HashSet<String> = covered.clone();
    let (mut top, mut beside) = (Vec::new(), Vec::new());
    for id in around.running.sessions() {
        // One with nothing said in it is not there to be shown.
        let Some(s) = store.summary(id).ok().filter(|s| s.messages > 0 && !covered.contains(id)) else { continue };
        let r = row(store, around, s, now)?;
        if rank(&r) < AT_REST {
            have.insert(id.to_string());
            top.push(r);
        } else {
            beside.push(r);
        }
    }
    for s in store.went_wrong(now - WRONG_FOR, WRONG)? {
        if have.insert(s.id.clone()) {
            let r = row(store, around, s, now)?;
            if rank(&r) < AT_REST {
                top.push(r);
            } else {
                // A program has it open and is about to say how it goes.
                have.remove(id_of(&r));
            }
        }
    }
    top.extend(jobs.iter().map(|j| {
        let mut j = j.clone();
        // A task asks through the session it is of. Where that one has no row of its own, the question is the task's.
        let session = j["session"].as_str().filter(|s| !have.contains(*s));
        let ask = session.and_then(|s| around.lent.get(s)?.ask.as_ref());
        if let Some(ask) = ask.filter(|a| a.starts_with(&format!("job:{}:", id_of(&j)))) {
            (j["state"], j["ask"]) = (json!("waiting"), json!(ask));
        }
        j
    }));
    top.sort_by_key(|r| (rank(r), std::cmp::Reverse(r["updated"].as_i64())));
    let mut page = Page::default();
    for r in top {
        // Those there is no room for come with the pages after it, each where its time puts it.
        if !page.takes(r, START.into()) {
            break;
        }
    }
    let top = page.rows.iter().filter(|r| r["kind"] == "chat").map(|r| id_of(r).to_string()).collect();
    if !page.more {
        store.newest(None, |s| {
            if have.contains(&s.id) {
                return Ok(true);
            }
            let place = place_of(&s);
            Ok(page.takes(row(store, around, s, now)?, place))
        })?;
    }
    let after = page.after().map(str::to_string);
    let on: HashSet<&str> = page.rows.iter().map(id_of).collect();
    beside.retain(|r| !on.contains(id_of(r)));
    Ok(Look { number: 0, page: page.rows, beside, after, covered, top })
}

/// The order of the top: what waits for the person, what works, what went wrong; then what is at rest or ended.
fn rank(row: &Value) -> u8 {
    match row["state"].as_str() {
        Some("waiting") => 0,
        Some("working") => 1,
        Some("failed" | "interrupted") => 2,
        _ => AT_REST,
    }
}

const AT_REST: u8 = 3;

/// A row as the protocol has it. None can only be a row with a field missing, which none of ours is.
fn told(row: &Value) -> Value {
    let list = json!({"type": "phone_list", "part": "change", "rows": [row], "at": 0});
    let mut m = shape::tell(Way::ComputerToPhone, &list).unwrap_or_default();
    m["rows"].as_array_mut().and_then(Vec::pop).unwrap_or_default()
}

/// A session's row.
fn row(store: &Store, around: &Around<'_>, s: Summary, now: i64) -> Read<Value> {
    let link = store.chat_link(&s.id)?;
    let r = around.running.row(store, s)?;
    let s = &r.session;
    let state = stands(&r);
    let lent = around.lent.get(&s.id);
    let (open, why) = reach(r.open.as_ref().map(|o| o.face.as_deref()), &s.mode, lent.is_some());
    // A driver is begun in a trusted folder alone. One that is open already runs with what its program was told.
    let why = if open.is_none() && !around.trusts(&s.folder) { Some(UNTRUSTED) } else { why };
    let mut v = json!({
        "id": s.id, "kind": "chat", "state": state, "session": s.id, "title": s.title,
        "folder": overview::shown(&s.folder), "since": r.since, "updated": s.updated, "open": open,
        "follow": why.is_none_or(|w| w == YOLO), "write": why.is_none(), "why": why,
        "ask": lent.and_then(|l| l.ask.as_deref()), "now": lent.and_then(|l| l.now.as_deref()),
    });
    if let Some(chat) = link.chat.filter(|_| !link.off) {
        v["chat"] = json!(chat);
        v["upto"] = json!(store.last_sent(&s.id)?.map(|(_, id)| id));
    }
    // Only a cost in the currency that every reader takes a bare number for: a row has no word for another.
    if let Some(c) = &r.cost
        && let [(currency, sum)] = c.by.as_slice()
        && currency == ca_llm::money::CURRENCY
    {
        v["cost"] = json!(sum.to_f64());
        v["cost_approx"] = json!(c.approx || c.partial);
    }
    // What came of it, for what ended lately.
    if now - s.updated < DAY && matches!(state, "failed" | "interrupted" | "stopped" | "done") {
        let came = store.came_to(&s.id, s.turns)?;
        v["first"] = json!(came.first);
        v["files"] =
            came.files.map_or(Value::Null, |f| json!({"count": f.count, "added": f.added, "removed": f.removed}));
    }
    Ok(told(&v))
}

/// How a session stands, in the protocol's words.
fn stands(r: &overview::Row) -> &'static str {
    match (r.state, r.ended.as_deref()) {
        (State::Waiting, _) => "waiting",
        (State::Working, _) => "working",
        (_, Some("failed")) => "failed",
        (State::Interrupted, _) | (_, Some("interrupted")) => "interrupted",
        (_, Some("stopped")) => "stopped",
        (_, Some("ok")) => "done",
        _ => "idle",
    }
}

pub const YOLO: &str =
    "Its mode is yolo, where nobody is asked before a command: words are sent to it on the computer alone.";

pub const UNTRUSTED: &str =
    "Its folder is not trusted on the computer: here it can be read. Trust it there to go on from a phone.";
const NOT_LENT: &str = "It is open in a program that has not joined your phones: here it can be read. If it stays so, restart that program.";

/// Where a session is open (`face`: none for one nobody has open, and none within for a program that does not say), and
/// why it cannot be followed or written in from a phone, when it cannot.
fn reach(face: Option<Option<&str>>, mode: &str, lent: bool) -> (Option<&'static str>, Option<&'static str>) {
    let yolo = (mode == "yolo").then_some(YOLO);
    let Some(face) = face else { return (None, yolo) };
    let (open, why) = match face {
        Some(face::WINDOW) => ("window", (!lent).then_some(NOT_LENT)),
        Some(face::BROWSER) => ("page", (!lent).then_some(NOT_LENT)),
        Some(face::EDITOR) => ("editor", (!lent).then_some(NOT_LENT)),
        Some(face::PHONE) => ("phone", None),
        Some(face::TERMINAL) => ("terminal", Some("It is open in a terminal on the computer: here it can be read.")),
        Some(face::RUN) => ("run", Some("It is a run with nobody at it: here it can be read.")),
        Some(face::SERVED) => ("run", Some("It is a task another agent gave: here it can be read.")),
        Some(face::REMOTE) => ("elsewhere", Some("It is open in a window on another computer: here it can be read.")),
        Some(face::HELD) => {
            ("elsewhere", Some("It goes on by itself since its window's connection dropped: here it can be read."))
        }
        Some(face::PET) => ("elsewhere", Some("It is the PET's own: here it can be read.")),
        _ => ("elsewhere", Some("Another Code Arena has it open: here it can be read.")),
    };
    (Some(open), why.or(yolo))
}

/// The work that is no chat of the person's: the schedules' runs, the sub-agents and the Arena agents' runs, those that
/// go on, went wrong lately or ended today; and the sessions the schedules' runs among them run in.
fn jobs(paths: &Paths, now: i64) -> (Vec<Value>, HashSet<String>) {
    let mut all = Vec::new();
    // A file that cannot be read is said where schedules are made.
    for s in schedules::load(&paths.config).unwrap_or_default() {
        all.extend(schedules::runs(&paths.config, &s.name).iter().filter_map(|r| run_row(&s, r, now)));
    }
    all.extend(kept(&paths.jobs_dir()).into_iter().filter_map(job_row));
    all.retain(|r| {
        let ago = now - r["updated"].as_i64().unwrap_or(0);
        match rank(r) {
            0 | 1 => true,
            2 => ago < WRONG_FOR,
            _ => ago < DAY,
        }
    });
    all.sort_by_key(|r| (rank(r), std::cmp::Reverse(r["updated"].as_i64()), id_of(r).to_string()));
    all.truncate(JOBS);
    let runs = all.iter().filter(|r| r["kind"] == "schedule");
    let covered = runs.filter_map(|r| r["session"].as_str().map(str::to_string)).collect();
    (all, covered)
}

/// How a schedule's run stands at `now` (seconds since 1970), in the protocol's words; none for one that was allowed, as
/// the run that took it up stands for it.
pub fn stood(r: &Run, now: i64) -> Option<&'static str> {
    Some(match r.outcome {
        Outcome::Running if r.live(now) => "working",
        Outcome::Running | Outcome::Interrupted => "interrupted",
        Outcome::Waiting => "waiting",
        Outcome::Ok => "done",
        Outcome::Failed { .. } | Outcome::Denied => "failed",
        Outcome::Stopped => "stopped",
        Outcome::Allowed => return None,
    })
}

/// A run of a schedule's; none for one that was allowed, as the run that took it up stands for it.
fn run_row(s: &schedules::Schedule, r: &Run, now: i64) -> Option<Value> {
    let state = stood(r, now / 1000)?;
    let folder = r.folder.as_ref().unwrap_or(&s.folder).display().to_string();
    let said = r.stats.as_ref().map(|s| s.summary.as_str()).filter(|s| !s.trim().is_empty());
    let first = match state {
        "working" => None,
        "waiting" => r.question.clone(),
        _ => said.map(str::to_string).or_else(|| (state == "failed").then(|| r.words(now / 1000))),
    };
    Some(told(&json!({
        "id": format!("schedule:{}:{}", s.name, r.id), "kind": "schedule", "state": state, "session": r.session,
        "title": s.name, "folder": overview::shown(&folder), "since": r.ended.unwrap_or(r.started) * 1000,
        "updated": r.ended.unwrap_or(r.started) * 1000, "first": first, "follow": false, "write": false,
        "ask": flows::question_of(&s.name, r), "why": "A schedule's run: its output can be read.",
    })))
}

/// A job's record as `ide_jobs` keeps it.
#[derive(Deserialize)]
struct Kept {
    #[serde(flatten)]
    job: Job,
    runner: Proc,
}

fn kept(dir: &Path) -> Vec<Kept> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect()
}

fn job_row(k: Kept) -> Option<Value> {
    let j = k.job;
    let kind = match j.kind {
        job::Kind::SubAgent => "sub-agent",
        job::Kind::Arena => "arena",
        _ => return None,
    };
    let state = match j.state {
        // What ran it ended first.
        job::State::Running | job::State::Waiting if k.runner.alive() == Some(false) => "interrupted",
        job::State::Running => "working",
        job::State::Waiting => "waiting",
        job::State::Completed => "done",
        job::State::Failed => "failed",
        job::State::Interrupted => "interrupted",
        job::State::Stopped => "stopped",
    };
    let folder = Some(&j.scope.folder).filter(|f| !f.is_empty()).map(|f| overview::shown(f));
    Some(told(&json!({
        "id": j.id, "kind": kind, "state": state, "session": j.owner.filter(|o| !o.is_empty()), "title": j.title, "folder": folder,
        "since": j.started_ms, "updated": j.ended_ms.or(j.started_ms).unwrap_or(0), "first": j.result,
        "follow": false, "write": false,
    })))
}

/// The titles of the Arena agents' runs that go on, as they are kept here: an agent's name, then what it was given.
pub fn arena_runs(jobs: &Path) -> Vec<String> {
    let all = kept(jobs).into_iter().map(|k| k.job).filter(|j| j.kind == job::Kind::Arena && !j.state.ended());
    all.map(|j| j.title).collect()
}

/// Whether some program has the session open.
pub fn live(paths: &Paths, session: &str) -> bool {
    Running::read(&paths.data).sessions().any(|s| s == session)
}

/// Why a phone can only read a session that nobody lends; none where a driver of its own may be begun for it: nobody has
/// it open, its folder is trusted, and no run of a schedule's is at work in it or waits for an answer.
pub fn only_read(store: &Store, paths: &Paths, s: Summary) -> Read<Option<String>> {
    let (session, folder) = (s.id.clone(), s.folder.clone());
    let r = Running::read(&paths.data).row(store, s)?;
    let (_, why) = reach(r.open.as_ref().map(|o| o.face.as_deref()), "", false);
    if let Some(why) = why {
        return Ok(Some(why.into()));
    }
    let why = if r.open.is_some() {
        // A driver of a phone process' that ended a moment ago, or of another's: gone in a moment.
        "Another program is about to end with it: open it again in a moment."
    } else if schedules::running_as(&paths.config, &session).is_some() {
        "A schedule's run works in it: here it can be read."
    } else if flows::waits_in(paths, &session) {
        "Its schedule's run waits for an answer: allow or deny that first."
    } else if !Path::new(&folder).is_dir() {
        "Its folder is not there: here it can be read."
    } else if !crate::ide_trust::trusted(&paths.data, Path::new(&folder)) {
        UNTRUSTED
    } else {
        return Ok(None);
    };
    Ok(Some(why.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;
    use ca_llm::money::Money;

    fn paths() -> (tempfile::TempDir, Paths) {
        let d = tempfile::tempdir().expect("temp");
        let p = Paths::under(d.path());
        (d, p)
    }

    fn asked(s: &Store, words: &str, ended: &str) -> String {
        let id = s.create("/w", "m", "ask").expect("create");
        s.append(&id, &Message::user(words), true).expect("append");
        s.append(&id, &Message::assistant("Done.\nMore."), false).expect("append");
        let f = json!({"ended": ended});
        s.merge_details(&id, 0, f.as_object().expect("object")).expect("ended");
        id
    }

    fn states(m: &Value) -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        m["rows"].as_array().expect("rows").iter().map(|r| (text(&r["title"]), text(&r["state"]))).collect()
    }

    fn run(p: &Paths, name: &str, id: &str, outcome: Outcome, session: &str) {
        let s = schedules::Schedule {
            name: name.into(),
            prompt: "p".into(),
            folder: "/w".into(),
            every: 3600,
            at: None,
            cron: None,
            mode: "plan".into(),
            model: None,
            added: 0,
            off: false,
            ext: Default::default(),
            last: None,
        };
        schedules::save(&p.config, &[s]).expect("save");
        let dir = schedules::runs_folder(&p.config, name);
        std::fs::create_dir_all(&dir).expect("dir");
        let t = now() / 1000;
        let r = json!({"id": id, "runner": Proc::of(std::process::id()), "started": t - 60, "ended": t,
            "outcome": outcome, "session": session, "log": dir.join("r.log"), "question": "run_shell npm test"});
        std::fs::write(dir.join(format!("{id}.json")), r.to_string()).expect("write");
    }

    fn now() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    #[test]
    fn what_waits_works_or_went_wrong_is_at_the_top_whatever_is_newer() {
        let (_d, p) = paths();
        let s = overview::store(&p.data).expect("store");
        for (words, ended) in
            [("cut off", "running"), ("failed", "failed"), ("fine", "ok"), ("ended by hand", "stopped")]
        {
            asked(&s, words, ended);
            // Told apart by when they were last worked in, in milliseconds.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let night = asked(&s, "the night's prompt", "ok");
        run(&p, "nightly", "20261225-0300", Outcome::Waiting, &night);
        let agent =
            Job { owner: Some(night.clone()), ..Job::new(job::Kind::SubAgent, "2", "Look round", job::State::Running) };
        crate::ide_jobs::keep(&p.jobs_dir(), &agent);
        let mut lists = Lists::default();
        let (m, told) = lists.first(&s, &p, now()).expect("read");
        let want = [
            ("nightly", "waiting"),
            ("Look round", "working"),
            ("failed", "failed"),
            ("cut off", "interrupted"),
            ("ended by hand", "stopped"),
            ("fine", "done"),
        ];
        assert_eq!(
            states(&m),
            want.map(|(t, s)| (t.to_string(), s.to_string())),
            "the run's row stands for its session"
        );
        let rows = m["rows"].as_array().expect("rows");
        assert_eq!(
            (&rows[0]["id"], &rows[0]["session"], &rows[0]["first"]),
            (&json!("schedule:nightly:20261225-0300"), &json!(night), &json!("run_shell npm test"))
        );
        assert_eq!((&rows[1]["id"], &rows[1]["kind"]), (&json!("sub-agent:2"), &json!("sub-agent")));
        assert_eq!(rows[5]["first"], "Done.");
        // An old failure is where its time puts it.
        let (m, _) = lists.first(&s, &p, now() + WRONG_FOR + DAY).expect("read");
        let titles: Vec<String> = states(&m).into_iter().map(|r| r.0).collect();
        assert_eq!(titles, ["nightly", "Look round", "ended by hand", "fine", "failed", "cut off"]);
        // The run is answered: its session's own row is there again, and the run's goes.
        let mut told = told;
        run(&p, "nightly", "20261225-0300", Outcome::Allowed, &night);
        let said = lists.changes(&s, &p, &mut told, now()).expect("read");
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(states(&said[0]), [("the night's prompt".to_string(), "done".to_string())]);
        assert_eq!(said[0]["gone"], json!(["schedule:nightly:20261225-0300"]));
        assert!(lists.changes(&s, &p, &mut told, now()).expect("read").is_empty(), "said once");
    }

    #[test]
    fn a_task_whose_session_has_no_row_waits_with_its_own_question() {
        let (_d, p) = paths();
        let s = overview::store(&p.data).expect("store");
        let agent = Job {
            owner: Some("empty".into()),
            ..Job::new(job::Kind::SubAgent, "empty/1", "Tidy", job::State::Running)
        };
        crate::ide_jobs::keep(&p.jobs_dir(), &agent);
        let mut lists = Lists::default();
        let row = |lists: &mut Lists| lists.first(&s, &p, now()).expect("read").0["rows"][0].clone();
        assert_eq!(row(&mut lists)["state"], "working");
        // The question of another of that session's changes nothing here.
        for (ask, state) in [("job:sub-agent:empty/10:1", "working"), ("job:sub-agent:empty/1:2", "waiting")] {
            lists.lent.insert("empty".into(), Lent { ask: Some(ask.into()), now: None });
            let r = row(&mut lists);
            assert_eq!((&r["state"], r["ask"].as_str()), (&json!(state), (state == "waiting").then_some(ask)));
        }
    }

    #[test]
    fn more_at_work_than_a_page_holds_are_all_told_over_the_pages() {
        let (_d, p) = paths();
        let s = overview::store(&p.data).expect("store");
        // The last one ended: in the list by its time alone.
        let ids: Vec<String> = (0..130).map(|n| asked(&s, &format!("{n}"), "running")).collect();
        s.merge_details(&ids[129], 0, json!({"ended": "ok"}).as_object().expect("object")).expect("ended");
        let live = p.data.join("live");
        std::fs::create_dir_all(&live).expect("live");
        let open: Vec<Value> = ids[..129].iter().map(|id| json!({"id": id, "state": "working", "since": 1})).collect();
        let lock = std::fs::File::create(live.join("1-a.lock")).expect("lock");
        lock.try_lock().expect("held");
        let record = json!({"pid": 1, "face": "window", "locked": true, "beat": now(), "sessions": open});
        std::fs::write(live.join("1-a.json"), record.to_string()).expect("record");
        let mut lists = Lists::default();
        let (mut m, mut told) = lists.first(&s, &p, now()).expect("read");
        assert_eq!(m["rows"].as_array().map(Vec::len), Some(ROWS));
        let mut seen: Vec<String> = Vec::new();
        loop {
            seen.extend(m["rows"].as_array().expect("rows").iter().map(|r| id_of(r).to_string()));
            let Some(after) = m["after"].as_str().map(str::to_string) else { break };
            m = lists.next(&s, &p, &after, Some(&mut told), now()).expect("read").expect("a place");
        }
        assert_eq!(seen.len(), 130, "none twice");
        assert_eq!(seen.into_iter().collect::<HashSet<_>>(), ids.into_iter().collect());
    }

    #[test]
    fn a_look_is_read_anew_only_when_something_changed() {
        let (_d, p) = paths();
        let (s, other) = (overview::store(&p.data).expect("store"), overview::store(&p.data).expect("store"));
        asked(&other, "one", "ok");
        let mut lists = Lists::default();
        // One moment for all of them: a row says less as time passes.
        let now = now();
        let mut look = || lists.look(&s, &p, now).expect("look").number;
        assert_eq!((look(), look()), (1, 1));
        asked(&other, "two", "ok");
        assert_eq!((look(), look()), (2, 2));
        run(&p, "nightly", "1", Outcome::Ok, "none");
        assert_eq!((look(), look()), (3, 3));
    }

    #[test]
    fn a_row_says_its_chat_its_cost_and_what_it_changed_and_only_a_cost_in_dollars() {
        let s = Store::in_memory().expect("store");
        let id = asked(&s, "one", "ok");
        s.link_chat(&id, "chat-1").expect("link");
        s.mark_sent(&id, &[(0, "5511".into()), (1, "5512".into())]).expect("sent");
        s.append(&id, &Message::tool("c", "ok"), false).expect("result");
        let d = json!({"diff": {"path": "a.rs", "added": 3, "removed": 1}});
        s.merge_details(&id, 2, d.as_object().expect("object")).expect("kept");
        let (_d, p) = paths();
        let (running, lent) = (Running::default(), HashMap::new());
        let around = Around::new(&running, &lent, &p);
        let read = |now: i64| row(&s, &around, s.summary(&id).expect("s"), now).expect("row");
        s.set_usage(&id, 0, &json!({"cost": 0.42, "currency": "$", "cost_approx": true})).expect("cost");
        let r = read(now());
        assert_eq!((&r["chat"], &r["upto"]), (&json!("chat-1"), &json!("5512")));
        assert_eq!((&r["cost"], &r["cost_approx"]), (&json!(Money::parse("0.42").expect("m").to_f64()), &json!(true)));
        assert_eq!(r["files"], json!({"count": 1, "added": 3, "removed": 1}));
        assert!(read(now() + 2 * DAY).get("files").is_none(), "of what ended lately alone");
        s.set_chat_off(&id, true).expect("off");
        assert!(read(now()).get("chat").is_none(), "it is kept apart from Arena");
        s.append(&id, &Message::user("two"), true).expect("append");
        s.append(&id, &Message::assistant("a"), false).expect("append");
        s.set_usage(&id, 3, &json!({"cost": 5, "currency": "EUR"})).expect("cost");
        assert!(read(now()).get("cost").is_none(), "of two currencies there is no one number");
    }

    #[test]
    fn a_place_is_read_back_and_nothing_else_is() {
        assert_eq!(place(START), Some((i64::MAX, "-")));
        assert_eq!(place("17:2026-1:a"), Some((17, "2026-1:a")));
        for t in ["", ":", "17", "17:", "+1:a", " 1:a", "9223372036854775808:a"] {
            assert_eq!(place(t), None, "{t:?}");
        }
    }

    #[test]
    fn a_message_of_rows_has_no_more_than_fit_the_line_and_the_rest_is_asked_for() {
        let (_d, p) = paths();
        let s = overview::store(&p.data).expect("store");
        // Letters that JSON writes with six.
        let folder = "\u{1}".repeat(4000);
        for n in 0..70 {
            let id = s.create(&folder, "m", "ask").expect("create");
            s.append(&id, &Message::user(format!("{n}")), true).expect("append");
        }
        let mut lists = Lists::default();
        let (mut m, _) = lists.first(&s, &p, now()).expect("read");
        let mut seen = 0;
        loop {
            assert!(m.to_string().len() < PAGE, "{}", m.to_string().len());
            seen += m["rows"].as_array().map_or(0, Vec::len);
            let Some(after) = m["after"].as_str().map(str::to_string) else { break };
            m = lists.next(&s, &p, &after, None, now()).expect("read").expect("a place");
        }
        assert_eq!(seen, 70);
    }
}
