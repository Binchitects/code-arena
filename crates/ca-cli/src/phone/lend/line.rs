//! The line on which a window, a browser's page or an editor's extension lends its session to the phone process, for as
//! long as phones are switched on: one thread of its own, whatever happens on it.
//!
//! The line says always how the session stands, and what the session says only from the moment a phone's word came: the
//! driver's messages are not even listened to before. The thread first sees to it that there is a phone process at all
//! (`phone_cli::as_set`): after an update of the program nothing else starts one where it does not come at login. It
//! ends when phones are switched off, and then nothing of it is there.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ca_core::Paths;
use ca_phone::wire::limits::LINE_LENT;
use ca_phone::wire::names::Way;
use ca_phone::wire::shape;
use ca_session::live;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout};

use super::{LINE, Teller, stands};
use crate::ide_ext::{Shared, send};
use crate::ide_phone::for_driver;
use crate::overview::face;
use crate::remote_face::begins_as;
use crate::resident::guard::PHONE;

/// After a line broke, or did not come: how long until the next is tried, twice as long each time.
const AGAIN: Duration = Duration::from_secs(2);
const AGAIN_MOST: Duration = Duration::from_secs(60);
/// How long the process has to take the line, and to take what is said on it.
const HELLO: Duration = Duration::from_secs(10);
const SAID: Duration = Duration::from_secs(30);
/// How long after a phone's last word an answer to it is still listened for, when no phone follows the session.
const ANSWERS: Duration = Duration::from_secs(600);
/// How long the process has to say whether a session of its own is free.
const FREE: Duration = Duration::from_secs(5);
/// How long the driver of a phone's session has to end.
const ENDS: Duration = Duration::from_secs(10);

/// Said where a phone works in the session somebody wants to open.
pub const AT_WORK: &str = "Your phone works in this chat: wait, or stop it there.";

/// The phone process' answer: whether the session is free, and its words.
type Have = (bool, Option<String>);

enum News {
    /// The driver works in this session now.
    Moved(Box<Shared>),
    /// A session is to be opened here that a driver of the phone process may have.
    Want(String, std::sync::mpsc::Sender<Have>),
}

/// The thread of this process, while there is one.
static LENDER: Mutex<Option<mpsc::UnboundedSender<News>>> = Mutex::new(None);

fn lender() -> MutexGuard<'static, Option<mpsc::UnboundedSender<News>>> {
    LENDER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What this program is on the line; none: it lends nothing (a terminal, the PET's own session, a window on another
/// computer, which its own computer's phones do not know, and a driver of the phone process').
pub fn is() -> Option<&'static str> {
    Some(match live::face().as_str() {
        face::WINDOW => "window",
        face::BROWSER => "page",
        face::EDITOR => "editor",
        _ => return None,
    })
}

/// Phones are on: the session is lent from here on, if it is not already. `now`: it is the one the driver works in,
/// and no older one that somebody still had.
pub fn lends(sh: &Shared, now: bool) {
    let Some(face) = is() else { return };
    let mut lender = lender();
    if let Some(l) = &*lender {
        // The thread takes itself away with the lock held: one that is there hears this.
        if now {
            let _ = l.send(News::Moved(Box::new(sh.clone())));
        }
        return;
    }
    let (tx, news) = mpsc::unbounded_channel();
    let sh = sh.clone();
    let begun = std::thread::Builder::new().name("phone-lend".into()).spawn(move || run(sh, face, news));
    match begun {
        Ok(_) => *lender = Some(tx),
        Err(e) => crate::log::line(&format!("the session is not lent to phones: {e}")),
    }
}

/// Phones were switched off: the process that is there looks at the settings at once and ends, instead of a while later.
pub fn off(paths: &Paths) {
    let paths = paths.clone();
    let _ = std::thread::Builder::new().name("phone-off".into()).spawn(move || {
        let _ = crate::phone_cli::as_set(&paths);
    });
}

/// `session` is about to be opened here. One that a driver of the phone process has is let go of there between turns;
/// a turn at work is not cut: why it cannot be opened is said instead. It waits for the other program for some seconds
/// at most, and not at all where no phone's driver has the session.
pub fn yields(data: &Path, session: &str) -> Result<(), String> {
    let all = live::read(&live::folder(&data.join("sessions.db")));
    let theirs = |l: &&live::Live| l.session == session && l.pid != std::process::id();
    if crate::remote_face::phone() {
        // The other way round: what another program has open is lent by it, or read only. A phone's driver never takes
        // it away.
        return match all.iter().find(theirs) {
            Some(l) => Err(format!("Another Code Arena has it open ({}, process {}).", l.face, l.pid)),
            None => Ok(()),
        };
    }
    let Some(there) = all.iter().filter(theirs).find(|l| l.face == face::PHONE) else { return Ok(()) };
    if there.state != live::State::Idle {
        return Err(AT_WORK.into());
    }
    // The lock is let go of before the wait: who switches phones on meanwhile is not held up by it.
    let lender = lender().clone();
    let asked = lender.and_then(|l| {
        let (tx, said) = std::sync::mpsc::channel();
        l.send(News::Want(session.to_string(), tx)).ok()?;
        said.recv_timeout(FREE).ok()
    });
    if let Some((false, why)) = asked {
        return Err(why.unwrap_or_else(|| AT_WORK.into()));
    }
    // It ends by the process' word; where the process does not know that word or is not there, by the one every driver
    // takes from the next, which a phone's hears between turns alone.
    match crate::remote_face::take_over(data, session, ENDS) {
        Ok(lock) => {
            drop(lock);
            Ok(())
        }
        Err(e) => {
            crate::log::line(&format!("a phone's session was not let go of: {e}"));
            Err(AT_WORK.into())
        }
    }
}

/// [`yields`] off the caller's thread.
pub async fn yields_here(data: &Path, session: &str) -> Result<(), String> {
    let (data, session) = (data.to_path_buf(), session.to_string());
    tokio::task::spawn_blocking(move || yields(&data, &session)).await.unwrap_or_else(|e| Err(e.to_string()))
}

fn run(sh: Shared, face: &'static str, news: mpsc::UnboundedReceiver<News>) {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            crate::log::line(&format!("the session is not lent to phones: {e}"));
            *lender() = None;
            return;
        }
    };
    let on = sh.kept.of::<crate::ide_phone::Phones>().switch();
    let paths = sh.paths.clone();
    rt.block_on(Lender { teller: Teller::new(sh), news, face, on, wants: vec![], paths }.runs());
}

/// How a line ended.
enum End {
    /// Phones were switched off.
    Off,
    /// The process does not take this program's sessions.
    No,
    Broke,
}

struct Lender {
    teller: Teller,
    news: mpsc::UnboundedReceiver<News>,
    face: &'static str,
    on: watch::Receiver<bool>,
    /// Who waits for the process' word on a session.
    wants: Vec<(String, std::sync::mpsc::Sender<Have>)>,
    paths: Paths,
}

impl Lender {
    async fn runs(mut self) {
        let mut wait = AGAIN;
        let mut said = String::new();
        let mut why = |e: String| {
            if e != said {
                crate::log::line(&format!("the session is not lent to phones: {e}"));
                said = e;
            }
        };
        loop {
            if !*self.on.borrow_and_update() {
                // Looked at again with the lock held: switched on in between, whoever did it finds this thread there.
                let mut lender = lender();
                if !*self.on.borrow() {
                    *lender = None;
                    return;
                }
                continue;
            }
            let began = Instant::now();
            match crate::phone_cli::as_set(&self.paths) {
                Ok(()) => match self.line().await {
                    Ok(End::Off) => continue,
                    Ok(End::No) => wait = AGAIN_MOST,
                    Ok(End::Broke) => {}
                    Err(e) => why(e.to_string()),
                },
                Err(e) => why(e),
            }
            // Nobody answers them now.
            self.wants.clear();
            if began.elapsed() > AGAIN_MOST {
                wait = AGAIN;
            }
            let until = Instant::now() + wait;
            wait = (wait * 2).min(AGAIN_MOST);
            loop {
                tokio::select! {
                    () = sleep_until(until) => break,
                    r = self.on.changed() => if r.is_err() || !*self.on.borrow() { break },
                    n = self.news.recv() => match n {
                        Some(News::Moved(sh)) => self.teller.moved(*sh),
                        Some(News::Want(..)) | None => {}
                    }
                }
            }
        }
    }

    /// One line, from its hello to its end.
    async fn line(&mut self) -> std::io::Result<End> {
        let Some((port, key)) = process(&self.paths.data) else {
            return Err(std::io::Error::other("the process phones are answered by is not there"));
        };
        let s = in_time(HELLO, TcpStream::connect(("127.0.0.1", port))).await?;
        // Its end is how the process hears that this program is gone, whatever this one started goes on.
        ca_pty::keep_socket(&s);
        s.set_nodelay(true)?;
        let (from, to) = s.into_split();
        let mut lines = Lines { from: BufReader::new(from), line: Vec::new() };
        let mut out = Out { to, waits: Vec::new() };
        out.put(&json!({"type": "lend_hello", "lend": LINE, "key": key, "version": ca_core::VERSION,
            "pid": std::process::id(), "face": self.face}));
        out.flush().await?;
        let Some(first) = in_time(HELLO, lines.next()).await? else { return Ok(End::Broke) };
        match heard(&first) {
            Some(m) if m["type"] == "lend_hello" && m["ok"] == true && m["lend"] == LINE => {}
            Some(m) if m["type"] == "lend_hello" => {
                let why = m["text"].as_str().unwrap_or("The Code Arena that answers phones is of another version.");
                crate::log::line(&format!("the session is not lent to phones: {}", crate::remote_face::plain(why)));
                return Ok(End::No);
            }
            _ => return Err(std::io::Error::other("the process phones are answered by said something else")),
        }
        let mut asked = Vec::new();
        let end = self.stays(&mut lines, &mut out, &mut asked).await;
        // Whoever asked to be let in is asked about on the next line anew, or not any more.
        for number in asked {
            send(&self.teller.sh.out, json!({"type": "phone_wants_end", "number": number}));
        }
        // Nobody follows the session any more, as far as this line goes.
        let session = self.teller.phones.now().session;
        self.teller.sh.post(json!({"type": "_lend_leave", "session": session}));
        self.teller.gone();
        end
    }

    /// `asked`: the numbers of the phones the window was told of, and not yet that they ask no more.
    async fn stays(
        &mut self,
        lines: &mut Lines<impl AsyncRead + Unpin>,
        out: &mut Out,
        asked: &mut Vec<u64>,
    ) -> std::io::Result<End> {
        let (mut now, mut ask) = (self.teller.phones.watch(), self.teller.asks.watch());
        let mut stood = Value::Null;
        let mut hears: Option<broadcast::Receiver<String>> = None;
        let mut quiet = Instant::now();
        loop {
            if let Ok(n) = self.news.try_recv() {
                self.news(n, out);
                continue;
            }
            // What stands now, when it is another than was said.
            let v = {
                let (now, ask) = (now.borrow_and_update(), ask.borrow_and_update());
                stands(&now, ask.as_deref())
            };
            if v != stood {
                out.put(&v);
                stood = v;
            }
            if hears.as_ref().is_none_or(broadcast::Receiver::is_empty) {
                out.flush().await?;
            }
            tokio::select! {
                _ = self.on.changed() => if !*self.on.borrow() { return Ok(End::Off) },
                n = self.news.recv() => if let Some(n) = n { self.news(n, out) },
                r = now.changed() => if r.is_err() { return Ok(End::Broke) },
                r = ask.changed() => if r.is_err() { return Ok(End::Broke) },
                l = lines.next() => {
                    let Some(l) = l? else { return Ok(End::Broke) };
                    let Some(m) = heard(&l) else { continue };
                    if m["type"] == "lend_have" {
                        self.have(&m);
                    } else if wants(self.face, &m, asked) {
                        send(&self.teller.sh.out, m);
                    } else if let Some(own) = for_driver(&m) {
                        // Listened to before the driver hears it: its answer is not missed.
                        hears.get_or_insert_with(|| self.teller.sh.out.subscribe());
                        quiet = Instant::now() + ANSWERS;
                        self.teller.sh.post(own);
                    }
                }
                r = next(&mut hears) => match r {
                    Ok(text) => {
                        // Another session's first words come after the news of it.
                        while let Ok(n) = self.news.try_recv() {
                            self.news(n, out);
                        }
                        if begins_as(&text, "bye") {
                            out.put(&json!({"type": "lend_session"}));
                            out.flush().await?;
                            return Ok(End::Broke);
                        }
                        for v in self.teller.lines(&text) {
                            out.put(&v);
                        }
                        if out.waits.len() > LINE_LENT {
                            out.flush().await?;
                        }
                    }
                    Err(RecvError::Lagged(_)) => if let Some(v) = self.teller.behind() { out.put(&v) },
                    Err(RecvError::Closed) => return Ok(End::Broke),
                },
                () = sleep_until(quiet), if hears.is_some() && !self.teller.follows() => hears = None,
            }
        }
    }

    fn news(&mut self, n: News, out: &mut Out) {
        match n {
            News::Moved(sh) => self.teller.moved(*sh),
            News::Want(session, tx) => {
                out.put(&json!({"type": "lend_want", "session": session}));
                self.wants.push((session, tx));
            }
        }
    }

    fn have(&mut self, m: &Value) {
        let session = m["session"].as_str().unwrap_or("");
        let said = (m["free"] == true, m["text"].as_str().map(crate::remote_face::plain));
        self.wants.retain(|(s, tx)| {
            if s == session {
                let _ = tx.send(said.clone());
            }
            s != session
        });
    }
}

/// Where the process that answers phones listens, and the key it is spoken to with. None where none runs: a file that
/// one left which was killed names a port that may be anybody's by now.
fn process(data: &Path) -> Option<(u16, String)> {
    if !matches!(PHONE.lock(data, Duration::ZERO), Ok(None)) {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(data.join(PHONE.file)).ok()?).ok()?;
    Some((u16::try_from(v["port"].as_u64()?).ok()?, v["key"].as_str()?.to_string()))
}

/// A line of the process', made anew.
fn heard(line: &str) -> Option<Value> {
    let m = serde_json::from_str(line).ok()?;
    shape::read(Way::ComputerToLender, &m).ok().map(|(_, m)| m)
}

/// Whether `m` is of a phone that asks to be let in, for the window to say though it never opened its dialog: the
/// person's answer goes by that one alone. `asked` holds the numbers of those that ask still.
fn wants(face: &str, m: &Value, asked: &mut Vec<u64>) -> bool {
    let name = m["type"].as_str().unwrap_or("");
    if face != "window" || !["phone_wants", "phone_wants_end"].contains(&name) {
        return false;
    }
    let number = m["number"].as_u64().unwrap_or(0);
    asked.retain(|n| *n != number);
    if name == "phone_wants" {
        asked.push(number);
    }
    true
}

async fn next(from: &mut Option<broadcast::Receiver<String>>) -> Result<String, RecvError> {
    match from {
        Some(from) => from.recv().await,
        None => std::future::pending().await,
    }
}

async fn in_time<T>(most: Duration, what: impl Future<Output = std::io::Result<T>>) -> std::io::Result<T> {
    timeout(most, what).await.map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
}

/// The lines of the process.
struct Lines<R> {
    from: BufReader<R>,
    line: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    /// The next one; none at the end. Let go of in between, what came of it stays.
    async fn next(&mut self) -> std::io::Result<Option<String>> {
        loop {
            let part = self.from.fill_buf().await?;
            if part.is_empty() {
                return Ok(None);
            }
            let end = part.iter().position(|b| *b == b'\n');
            let n = end.map_or(part.len(), |n| n + 1);
            self.line.extend_from_slice(&part[..n]);
            self.from.consume(n);
            if self.line.len() > LINE_LENT {
                return Err(std::io::Error::other("a line that is too long"));
            }
            if end.is_some() {
                let line = std::mem::take(&mut self.line);
                return String::from_utf8(line).map(Some).map_err(std::io::Error::other);
            }
        }
    }
}

/// What is said to the process: gathered, and written when nothing more is there to be said.
struct Out {
    to: OwnedWriteHalf,
    waits: Vec<u8>,
}

impl Out {
    fn put(&mut self, m: &Value) {
        let line = m.to_string();
        if line.len() >= LINE_LENT {
            crate::log::line(&format!("a message too long for phones was left out: {}", m["m"]["type"]));
            return;
        }
        self.waits.extend_from_slice(line.as_bytes());
        self.waits.push(b'\n');
    }

    async fn flush(&mut self) -> std::io::Result<()> {
        if self.waits.is_empty() {
            return Ok(());
        }
        in_time(SAID, self.to.write_all(&self.waits)).await?;
        self.waits.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_that_comes_in_parts_is_read_whole_though_it_was_let_go_of_in_between() {
        let (mut to, from) = tokio::io::duplex(64);
        let mut lines = Lines { from: BufReader::new(from), line: Vec::new() };
        to.write_all(b"{\"a\":").await.expect("written");
        assert!(timeout(Duration::from_millis(20), lines.next()).await.is_err(), "it is not whole yet");
        to.write_all(b"1}\n{\"b\":2}\nrest").await.expect("written");
        assert_eq!(lines.next().await.expect("read").as_deref(), Some("{\"a\":1}\n"));
        assert_eq!(lines.next().await.expect("read").as_deref(), Some("{\"b\":2}\n"));
        drop(to);
        assert_eq!(lines.next().await.expect("read"), None, "what is no line is none");
    }

    #[test]
    fn a_file_whose_process_has_gone_names_nobody() {
        let d = tempfile::tempdir().expect("data");
        let file = json!({"format": 1, "port": 4, "key": "k", "pid": 1, "version": "1"});
        std::fs::write(d.path().join(PHONE.file), file.to_string()).expect("written");
        assert_eq!(process(d.path()), None);
        let _runs = PHONE.lock(d.path(), Duration::from_secs(30)).expect("asked").expect("free");
        assert_eq!(process(d.path()), Some((4, "k".to_string())));
    }

    #[test]
    fn who_asks_to_be_let_in_is_passed_on_to_a_window_alone_and_known_until_it_asks_no_more() {
        let line =
            "{\"type\":\"phone_wants\",\"number\":4,\"name\":\"Pixel\",\"address\":\"10.0.0.2\",\"digits\":\"111222\"}";
        let m = heard(line).expect("the process may say it");
        let mut asked = Vec::new();
        for face in ["page", "editor"] {
            assert!(!wants(face, &m, &mut asked) && asked.is_empty());
        }
        assert!(wants("window", &m, &mut asked) && wants("window", &m, &mut asked));
        assert_eq!(asked, [4], "told twice it is one");
        assert!(wants("window", &json!({"type": "phone_wants_end", "number": 4}), &mut asked) && asked.is_empty());
        assert!(!wants("window", &json!({"type": "lend_leave"}), &mut asked));
    }

    #[test]
    fn only_what_the_process_may_say_is_heard() {
        assert_eq!(heard("{\"type\":\"lend_leave\",\"session\":\"s\",\"x\":1}"), {
            Some(json!({"type": "lend_leave", "session": "s"}))
        });
        for no in ["{\"type\":\"send\",\"text\":\"x\"}", "{\"type\":\"_lend_leave\",\"session\":\"s\"}", "x", ""] {
            assert_eq!(heard(no), None, "{no}");
        }
    }
}
