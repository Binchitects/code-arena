//! An IDE's side of the process that stays: it is started when `pet.background` wants it and none is there, joined,
//! told how the work here stands, and may ask this window for two things (`ides::Do`): to come to the front, and to
//! show its own PET where no card can be shown.
//!
//! The window hears `pet_resident{there, open}` (`open`: it opens its own PET, as without this) and says `pet_word`
//! when the person asks for the PET. None of these reaches the session's driver.

use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::sync::mpsc::UnboundedSender;

use super::guard::{self, Verb};
use super::ides::{self, Do};
use super::page::Person;

type Msg = (u64, Value);

/// How long one that was started has to answer before the IDE shows its own PET.
const COMES: Duration = Duration::from_secs(3);
/// The same when one of another version is there, which ends first.
const REPLACED: Duration = Duration::from_secs(8);

/// What the thread that holds the link is told.
enum Order {
    /// The person asks for the PET.
    Word,
    /// A line for the process that stays.
    Up(Value),
    /// The person's settings changed.
    Settings,
    /// The link of this number has ended.
    Lost(u64),
}

/// The window's messages, those for the process that stays taken out of them. `holder`: this IDE would have shown its
/// own PET at its start.
pub fn local(
    folder: PathBuf,
    holder: bool,
    to_driver: UnboundedSender<Msg>,
    to_ui: &broadcast::Sender<String>,
) -> UnboundedSender<Msg> {
    let (orders, heard) = mpsc::channel();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Msg>();
    let (word, driver) = (orders.clone(), to_driver.clone());
    tokio::spawn(async move {
        while let Some((face, m)) = rx.recv().await {
            if m["type"] == "pet_word" {
                let _ = word.send(Order::Word);
            } else if driver.send((face, m)).is_err() {
                break;
            }
        }
    });
    let mut said = to_ui.subscribe();
    let (up, mut asked) = (orders.clone(), false);
    tokio::spawn(async move {
        loop {
            match said.recv().await {
                Ok(text) => {
                    let Some(order) = order_of(&text) else { continue };
                    if !asked {
                        asked = true;
                        // How the work stands is said from the first one that asks for the characters on.
                        let _ = to_driver.send((0, json!({"type": "pets"})));
                    }
                    if up.send(order).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let link = Link {
        person: Person::here(),
        folder: folder.display().to_string(),
        to_ui: to_ui.clone(),
        orders,
        out: None,
        n: 0,
        now: None,
    };
    let _ = std::thread::Builder::new().name("pet-join".into()).spawn(move || link.run(holder, &heard));
    tx
}

/// What a message of the session's means to the process that stays. It is read only when its kind is one of the three:
/// a streamed answer's words cost a look for them each and no more.
fn order_of(text: &str) -> Option<Order> {
    let kind = ["pet_now", "settings", "state"].into_iter().find(|k| text.contains(&format!("\"type\":\"{k}\"")))?;
    let m: Value = serde_json::from_str(text).ok()?;
    match kind {
        _ if m["type"] != kind => None,
        "pet_now" => Some(Order::Up(json!({"now": {"state": m["state"], "count": m["count"], "since": m["since"]}}))),
        "settings" => Some(Order::Settings),
        _ => m["folder"].as_str().filter(|f| !f.is_empty()).map(|f| Order::Up(json!({"folder": f}))),
    }
}

struct Link {
    person: Person,
    folder: String,
    to_ui: broadcast::Sender<String>,
    orders: mpsc::Sender<Order>,
    out: Option<TcpStream>,
    /// This link's number: the end of an earlier one is not this one's.
    n: u64,
    /// How the work stands, for the next one that is joined.
    now: Option<Value>,
}

impl Link {
    fn run(mut self, holder: bool, orders: &mpsc::Receiver<Order>) {
        let mut wanted = super::wanted(&self.person.settings());
        if wanted && !self.join() {
            self.window(&json!({"type": "pet_resident", "there": false, "open": holder}));
        }
        for order in orders {
            match order {
                Order::Word => self.asked(),
                Order::Up(line) => {
                    if line["now"].is_object() {
                        self.now = Some(line.clone());
                    }
                    if let Some(folder) = line["folder"].as_str() {
                        self.folder = folder.to_string();
                    }
                    self.up(&line);
                }
                Order::Settings => {
                    let was = std::mem::replace(&mut wanted, super::wanted(&self.person.settings()));
                    self.up(&json!({"settings": true}));
                    // Turned on just now. One the person has quit is not brought back by another setting.
                    if wanted && !was && self.out.is_none() && !self.join() {
                        self.window(&json!({"type": "pet_resident", "there": false, "open": holder}));
                    }
                }
                Order::Lost(n) => {
                    if n == self.n && self.out.take().is_some() {
                        self.window(&json!({"type": "pet_resident", "there": false, "open": false}));
                    }
                }
            }
        }
    }

    fn window(&self, m: &Value) {
        let _ = self.to_ui.send(m.to_string());
    }

    fn up(&mut self, line: &Value) {
        if let Some(out) = &mut self.out {
            let _ = out.write_all(format!("{line}\n").as_bytes());
        }
    }

    /// The person asked for the PET: the one there shows it or hides it; none there: one is started, which shows it.
    fn asked(&mut self) {
        let data = &self.person.paths.data;
        let how = how(super::wanted(&self.person.settings()), self.out.is_some());
        let there = how == How::Word && guard::PET.there(data).is_some_and(|t| t.say(Verb::Pet).is_ok());
        if !there && (how == How::Own || !self.join()) {
            self.window(&json!({"type": "pet_toggle", "own": true}));
        }
    }

    /// Joins the one that is there, or starts one; false when none has answered in time.
    fn join(&mut self) -> bool {
        let data = self.person.paths.data.clone();
        let begun = Instant::now();
        let (mut until, mut started) = (begun + COMES, false);
        loop {
            // One left behind on a desktop that is no more goes, and the one started here takes its place.
            match guard::PET.here(&data).map(|t| t.join(&self.folder)) {
                Some(Ok(Ok(link))) => {
                    self.joined(link);
                    return true;
                }
                // Of another version: it ends as soon as nothing is at work in it.
                Some(Ok(Err(_))) => until = begun + REPLACED,
                _ => {}
            }
            if !std::mem::replace(&mut started, true) {
                crate::pet_login::repair();
                if let Err(e) = super::start(&crate::ide_pets::program(), false) {
                    crate::log::line(&format!("the PET's process was not started: {e}"));
                    return false;
                }
            }
            if Instant::now() >= until {
                crate::log::line("the PET's process did not answer: the IDE shows its own PET");
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn joined(&mut self, mut link: BufReader<TcpStream>) {
        self.n += 1;
        self.out = link.get_ref().try_clone().ok();
        if let Some(now) = self.now.clone() {
            self.up(&now);
        }
        self.window(&json!({"type": "pet_resident", "there": true}));
        let (n, orders, to_ui) = (self.n, self.orders.clone(), self.to_ui.clone());
        std::thread::spawn(move || {
            while let Ok(line) = guard::line(&mut link, ides::MOST) {
                if line.is_empty() {
                    break;
                }
                match Do::of(&line) {
                    Some(what) => drop(to_ui.send(asks(what).to_string())),
                    None => crate::log::line("the PET's process said what means nothing here: passed over"),
                }
            }
            let _ = orders.send(Order::Lost(n));
        });
    }
}

/// How the PET the person asks for comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// This IDE's own, at once: no process stays by the settings as they are now (turned off while this IDE was open),
    /// and one started would only say so, after the window had waited for it.
    Own,
    /// A word to the one that is joined.
    Word,
    /// One is joined first, started when none is there.
    Join,
}

fn how(wanted: bool, joined: bool) -> How {
    match (wanted, joined) {
        (false, _) => How::Own,
        (true, true) => How::Word,
        (true, false) => How::Join,
    }
}

/// What the window is told for a word of the process that stays: all that it can have it do.
fn asks(what: Do) -> Value {
    match what {
        Do::Card => json!({"type": "pet_toggle", "own": true}),
        Do::Show => json!({"type": "window_show"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_kinds_of_the_sessions_messages_go_up_and_no_word_of_a_chat() {
        let up = |m: Value| match order_of(&m.to_string()) {
            Some(Order::Up(v)) => Some(v),
            Some(Order::Settings) => Some(json!("settings")),
            _ => None,
        };
        let now = json!({"type": "pet_now", "state": "asks", "count": 1, "since": 5, "title": "secret"});
        assert_eq!(up(now), Some(json!({"now": {"state": "asks", "count": 1, "since": 5}})));
        assert_eq!(up(json!({"type": "state", "folder": "/w", "messages": ["x"]})), Some(json!({"folder": "/w"})));
        assert_eq!(up(json!({"type": "settings", "values": {}})), Some(json!("settings")));
        for no in [
            json!({"type": "delta", "text": "{\"type\":\"pet_now\"}"}),
            json!({"type": "tool", "of": {"type": "state", "folder": "/x"}}),
            json!({"type": "state"}),
        ] {
            assert_eq!(up(no.clone()), None, "{no}");
        }
    }

    #[test]
    fn with_the_pet_that_stays_turned_off_meanwhile_the_ides_own_comes_and_none_is_started_or_waited_for() {
        assert_eq!((how(false, false), how(false, true)), (How::Own, How::Own));
        assert_eq!((how(true, true), how(true, false)), (How::Word, How::Join));
        let home = tempfile::tempdir().expect("home");
        let paths = ca_core::Paths { config: home.path().join("config"), data: home.path().join("data") };
        let (to_ui, mut said) = broadcast::channel(4);
        let (orders, _heard) = mpsc::channel();
        let person = Person { paths, home: None };
        let mut link = Link { person, folder: "/w".into(), to_ui, orders, out: None, n: 0, now: None };
        // No settings file: the PET is off.
        link.asked();
        let told: Value = serde_json::from_str(&said.try_recv().expect("told at once")).expect("json");
        assert_eq!(told, json!({"type": "pet_toggle", "own": true}));
        assert!(!home.path().join("data").exists(), "nothing was started, and nothing looked for");
    }

    #[test]
    fn it_can_have_the_window_come_and_its_own_pet_show_and_nothing_else() {
        assert_eq!(asks(Do::Show), json!({"type": "window_show"}));
        assert_eq!(asks(Do::Card), json!({"type": "pet_toggle", "own": true}));
    }
}
