//! The app's own engine and the program's own phone process, each as it ships, speaking with each other: the engine with
//! the stand-in shell of its tests, `code-arena phone serve` on 127.0.0.1 with a real store of sessions, and between them
//! a real line with real keys. What either does alone is held elsewhere (`phone_door.rs`, `phone_desk.rs` and the tests of
//! `crates/ca-phone`, each against a stand-in for the other); here is what they must agree on.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_llm::Message;
use ca_phone::wire::code::Code;
use ca_phone::wire::{keys, limits, names};
use ca_phone::words::lists as words;
use ca_phone::{Engine, Key};
use ca_session::Store;
use serde_json::{Value, json};

#[path = "../../ca-phone/tests/stand_in/shell.rs"]
mod shell;
use shell::StandIn;

/// What a wait for something that must come gives up after: never what a test measures.
const LONG: Duration = Duration::from_secs(60);
/// What the computer serves.
const CAN: [&str; 10] = ["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"];
const LOOK: [&str; 1] = ["look"];
const ALL: [&str; 3] = ["look", "answer", "work"];

fn wait<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LONG;
    loop {
        if let Some(found) = is() {
            return found;
        }
        assert!(Instant::now() < end, "{what}: it did not come");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

// ---- the computer ----

/// The process `pid` ended with no word to it.
fn ended(pid: u64) -> std::io::Result<Output> {
    let kill = if cfg!(windows) { format!("taskkill /F /PID {pid}") } else { format!("kill -9 {pid}") };
    let (shell, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
    Command::new(shell).args([flag, &kill]).output()
}

/// A computer of its own: its settings, its sessions and the process that answers phones.
struct Home {
    dir: tempfile::TempDir,
    program: PathBuf,
}

impl Drop for Home {
    fn drop(&mut self) {
        // The process ends by its own word; one that hangs is not left behind either.
        let pid = self.instance().and_then(|i| i["pid"].as_u64());
        let _ = self.phone(&["off"]);
        if let Some(pid) = pid.filter(|_| self.instance().is_some()) {
            let _ = ended(pid);
        }
    }
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().expect("home");
        let home = Home { dir, program: PathBuf::from(env!("CARGO_BIN_EXE_code-arena")) };
        let config = home.dir.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        std::fs::create_dir_all(home.data()).expect("data");
        std::fs::write(config.join("settings.json"), json!({"phone.listen": ["127.0.0.1"]}).to_string()).expect("kept");
        home
    }

    /// With phones switched on, and the process there.
    fn on() -> Home {
        let home = Home::new();
        home.says(&["on"]);
        home
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn phone(&self, args: &[&str]) -> Output {
        let mut c = Command::new(&self.program);
        c.arg("phone").args(args).current_dir(self.dir.path());
        c.env("CODE_ARENA_HOME", self.dir.path()).env("NO_COLOR", "1").stdin(Stdio::null());
        c.output().expect("runs")
    }

    /// A command that has to work: what it says.
    fn says(&self, args: &[&str]) -> String {
        let out = self.phone(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("words")
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.says(&["status", "--json"])).expect("json")
    }

    fn instance(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.data().join("phone.instance")).ok()?).ok()
    }

    /// The process gone from one moment to the next, as with a computer that lost its current.
    fn kill(&self) {
        let pid = self.instance().expect("it is there")["pid"].as_u64().expect("pid");
        assert!(ended(pid).expect("runs").status.success());
    }

    fn port(&self) -> u16 {
        let status = self.status();
        assert_eq!(status["process"]["addresses"], json!(["127.0.0.1"]), "{status}");
        u16::try_from(status["process"]["port"].as_u64().expect("a port")).expect("a port")
    }

    /// The paired phones as they are written down.
    fn kept(&self) -> Vec<Value> {
        let Ok(text) = std::fs::read(self.data().join("phone/phones.json")) else { return Vec::new() };
        let all: Value = serde_json::from_slice(&text).expect("json");
        all["phones"].as_array().cloned().unwrap_or_default()
    }

    /// So many phones have a line now.
    fn here(&self, many: u64) {
        wait("so many are connected", || (self.status()["process"]["here"] == many).then_some(()));
    }

    /// The store, as another program of the person's has it open.
    fn store(&self) -> Store {
        Store::open(&self.data().join("sessions.db")).expect("store")
    }

    /// A session begun with these words, which are its title, and answered.
    fn session(&self, asked: &str, answer: &str) -> String {
        let store = self.store();
        let id = store.create("/home/sara/shop", "m", "ask").expect("create");
        turn(&store, &id, asked, answer);
        id
    }
}

fn turn(store: &Store, id: &str, asked: &str, answer: &str) {
    let seq = store.append(id, &Message::user(asked), true).expect("user");
    store.append(id, &Message::assistant(answer), false).expect("assistant");
    let mut how = serde_json::Map::new();
    how.insert("ended".into(), json!("ok"));
    store.merge_details(id, seq, &how).expect("ended");
}

fn row(session: &str) -> String {
    format!("s:{session}")
}

/// The window's dialog, or `code-arena phone add`: the person at the computer.
struct Person(BufReader<TcpStream>);

impl Person {
    fn at(home: &Home) -> Person {
        let there = home.instance().expect("it is there");
        let port = there["port"].as_u64().expect("port");
        let s = TcpStream::connect(("127.0.0.1", port as u16)).expect("connects");
        s.set_read_timeout(Some(LONG)).expect("a limit");
        let mut person = Person(BufReader::new(s));
        person.says(json!({"key": there["key"], "verb": "words"}));
        assert_eq!(person.read()["ok"], true);
        person.says(json!({"type": "phones"}));
        person.hears("phones");
        person
    }

    fn says(&mut self, m: Value) {
        self.0.get_mut().write_all(format!("{m}\n").as_bytes()).expect("said");
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.0.read_line(&mut line).expect("read") > 0, "the line ended");
        serde_json::from_str(&line).expect("json")
    }

    /// The next message of that name; others meanwhile are passed over.
    fn hears(&mut self, name: &str) -> Value {
        loop {
            let m = self.read();
            if m["type"] == name {
                return m;
            }
        }
    }

    /// The text of a new code, as it is shown for the camera and to be copied.
    fn code(&mut self) -> String {
        self.says(json!({"type": "phone_code"}));
        self.hears("phone_code")["text"].as_str().expect("text").to_string()
    }

    fn answers(&mut self, wants: &Value, rights: &[&str]) {
        self.says(json!({"type": "phone_allow", "number": wants["number"], "rights": rights}));
    }
}

/// The text of a code that leads to another port.
fn by_way_of(code: &str, port: u16) -> String {
    Code { port, ..Code::read(code).expect("a code") }.text().expect("a text")
}

// ---- the way between them ----

/// A way to the computer that the test has in its hand: it counts who comes, and cuts the line in the middle of what the
/// computer says.
struct Way {
    port: u16,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    came: usize,
    /// How many bytes more the phone is given of what the computer says, before the line is cut.
    left: Option<usize>,
    /// Everything the phone sent, as it was on the network.
    sent: Vec<u8>,
}

fn held(seen: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Way {
    fn to(port: u16) -> Way {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
        let way = Way { port: listener.local_addr().expect("address").port(), seen: Arc::default() };
        let seen = way.seen.clone();
        std::thread::spawn(move || {
            for phone in listener.incoming().flatten() {
                held(&seen).came += 1;
                let Ok(computer) = TcpStream::connect(("127.0.0.1", port)) else { continue };
                let ends = [phone.try_clone().expect("clone"), computer.try_clone().expect("clone")];
                let (up, down) = (seen.clone(), seen.clone());
                std::thread::spawn(move || {
                    carry(phone, computer, |bytes| {
                        held(&up).sent.extend(bytes);
                        bytes.len()
                    })
                });
                let [phone, computer] = ends;
                std::thread::spawn(move || {
                    carry(computer, phone, |bytes| {
                        let mut seen = held(&down);
                        let Some(left) = seen.left else { return bytes.len() };
                        seen.left = if left < bytes.len() { None } else { Some(left - bytes.len()) };
                        left.min(bytes.len())
                    })
                });
            }
        });
        way
    }

    fn came(&self) -> usize {
        held(&self.seen).came
    }

    fn cut_after(&self, bytes: usize) {
        held(&self.seen).left = Some(bytes);
    }
}

/// Carries bytes on until an end closes, or `most` lets less through than came: then both ends are closed.
fn carry(mut from: TcpStream, mut to: TcpStream, most: impl Fn(&[u8]) -> usize) {
    let mut piece = [0; 4096];
    while let Ok(n) = from.read(&mut piece) {
        let goes = if n == 0 { 0 } else { most(&piece[..n]) };
        if to.write_all(&piece[..goes]).is_err() || goes < n || n == 0 {
            break;
        }
    }
    let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
}

// ---- the phone ----

struct App {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    name: String,
    folder: Arc<tempfile::TempDir>,
}

impl App {
    fn new(name: &str) -> App {
        App::on(name, Arc::new(tempfile::tempdir().expect("folder")))
    }

    /// The app started on this folder, in front, its page there.
    fn on(name: &str, folder: Arc<tempfile::TempDir>) -> App {
        let shell = StandIn::kept(folder.path());
        let setup = json!({"folder": folder.path().join("engine"), "name": name, "app": "2.13.0", "android": "16"});
        let engine = Arc::new(Engine::start(setup.to_string().as_bytes(), shell.clone()).expect("started"));
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        let app = App { engine, shell, name: name.into(), folder };
        app.page(json!({"type": "page_ready"}));
        app
    }

    /// The app closed and opened again: the same phone.
    fn again(self) -> App {
        let App { engine, shell, name, folder } = self;
        drop((engine, shell));
        App::on(&name, folder)
    }

    fn id(&self) -> String {
        keys::phone_id(&self.shell.spki(Key::Who))
    }

    fn page(&self, m: Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn says(&self, m: Value) {
        self.engine.shell(m.to_string().as_bytes(), None);
    }

    /// The page asks, and this is the answer: a message of the asked one's name, or a note in words.
    fn asks(&self, mut m: Value) -> Value {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);
        let n = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m["n"] = json!(n);
        self.page(m);
        self.shell.page(move |m| m["n"] == n)
    }

    /// Reads a code and presses Allow on the phone's own sheet.
    fn reads(&self, code: &str) {
        self.shell.forget();
        self.says(json!({"type": "shell_code", "text": code}));
        let sheet = self.shell.shell(is("show_sheet"));
        self.shell.press(&self.engine, sheet["sheet"].as_u64().expect("number"), "allow");
    }

    fn pairing(&self, state: &str) -> Value {
        self.shell.shell(|m| m["type"] == "show_pairing" && m["state"] == state)
    }

    /// Paired by a code's text, compared and allowed as people do it.
    fn pairs(&self, person: &mut Person, code: &str, rights: &[&str]) {
        self.reads(code);
        let wants = person.hears("phone_wants");
        assert_eq!(
            (wants["name"].as_str(), digits(&wants)),
            (Some(self.name.as_str()), digits(&self.pairing("waits")))
        );
        person.answers(&wants, rights);
        self.pairing("paired");
        self.up();
    }

    fn paired(home: &Home, name: &str, rights: &[&str]) -> App {
        let (app, mut person) = (App::new(name), Person::at(home));
        let code = person.code();
        app.pairs(&mut person, &code, rights);
        app
    }

    /// Whether any file of the engine's holds these words.
    fn keeps(&self, words: &str) -> bool {
        let files = std::fs::read_dir(self.folder.path().join("engine")).expect("its folder");
        let read = files.filter_map(|f| std::fs::read(f.expect("a file").path()).ok());
        read.into_iter().any(|bytes| bytes.windows(words.len()).any(|w| w == words.as_bytes()))
    }

    /// The page is told that the computer answers.
    fn up(&self) -> Value {
        self.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false)
    }

    /// The page is told that it does not, and how that is said.
    fn away(&self) -> Value {
        self.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true)
    }

    /// A list that holds this row, said by itself or asked for.
    fn lists(&self, row: &str) -> Value {
        self.shell.page(|m| m["type"] == "phone_list" && find(m, row).is_some())
    }

    fn thread(&self, row: &str, before: Value) -> Value {
        self.asks(json!({"type": "phone_thread", "row": row, "before": before}))
    }

    /// The thread as the computer gives it, asked for until it is there: the line may be up a moment before the list.
    fn read_there(&self, row: &str) -> Value {
        wait("the thread from the computer", || Some(self.thread(row, Value::Null)).filter(|t| t["way"] == "computer"))
    }
}

/// The six digits, however they are set.
fn digits(m: &Value) -> String {
    let six: String = m["digits"].as_str().expect("digits").chars().filter(char::is_ascii_digit).collect();
    assert_eq!(six.len(), 6, "{m}");
    six
}

fn find<'a>(list: &'a Value, row: &str) -> Option<&'a Value> {
    list["rows"].as_array()?.iter().find(|r| r["row"] == row)
}

fn texts(thread: &Value) -> Vec<String> {
    let all = thread["messages"].as_array().into_iter().flatten();
    all.filter_map(|m| m["text"].as_str().map(str::to_string)).collect()
}

/// Every word that is for a person: no word of the protocol's own is in it.
fn plain(text: &Value) -> &str {
    let text = text.as_str().expect("words");
    assert!(text.ends_with('.') && !text.contains('_') && !text.contains('{'), "{text}");
    text
}

// ---- pairing ----

#[test]
fn a_phone_is_paired_by_the_codes_text_with_the_same_digits_on_both_sides_and_an_allow_on_the_computer() {
    let home = Home::on();
    let id = home.session("Why is the basket's total wrong?", "The coupon is taken off twice.");
    let mut person = Person::at(&home);
    let code = person.code();
    let app = App::new("Pixel 8");
    app.reads(&code);
    let wants = person.hears("phone_wants");
    let waits = app.pairing("waits");
    assert_eq!(digits(&waits), digits(&wants));
    assert_eq!((&wants["name"], &wants["address"]), (&json!("Pixel 8"), &json!("127.0.0.1")));
    // Neither side keeps or tells anything before the person's Allow.
    assert!(home.kept().is_empty() && !app.folder.path().join("engine/paired.json").exists());
    assert!(!app.shell.pages().iter().any(|m| m["computer"]["known"] == true || find(m, &row(&id)).is_some()));

    person.answers(&wants, &LOOK);
    assert_eq!(person.hears("phone_code_end")["why"], "used");
    let name = Code::read(&code).expect("a code").name;
    assert_eq!(app.pairing("paired")["computer"], name);
    let state = app.up();
    assert_eq!((&state["computer"]["name"], &state["rights"]), (&json!(name), &json!(["look"])));
    assert_eq!(state["can"], json!(CAN));
    let listed = app.lists(&row(&id));
    let there = find(&listed, &row(&id)).expect("listed");
    assert_eq!((&there["title"], &there["way"]), (&json!("Why is the basket's total wrong?"), &json!("computer")));
    let kept = home.kept();
    assert_eq!((kept.len(), &kept[0]["id"], &kept[0]["name"]), (1, &json!(app.id()), &json!("Pixel 8")));
    // What the computer will check this phone's proof and its every yes by are the keys of its keystore, each its own.
    let key = |which| json!(STANDARD.encode(app.shell.spki(which)));
    assert_eq!((&kept[0]["who"], &kept[0]["yes"]), (&key(Key::Who), &key(Key::Yes)));
    assert_ne!(kept[0]["who"], kept[0]["yes"]);
    // The key for a yes is not used by any of it.
    assert!(app.shell.signs().iter().all(|(key, sheet)| (*key, *sheet) == (Key::Who, 0)));

    // Closed and opened again it is the same phone: it signs in by its key, and nobody is asked.
    let app = app.again();
    app.up();
    assert_eq!(app.read_there(&row(&id))["title"], "Why is the basket's total wrong?");
    assert_eq!(home.kept().len(), 1);
}

#[test]
fn a_no_on_the_computer_is_said_on_the_phone_and_nothing_is_kept_on_either() {
    let home = Home::on();
    let mut person = Person::at(&home);
    let code = person.code();
    let app = App::new("Pixel 8");
    app.reads(&code);
    app.pairing("waits");
    let wants = person.hears("phone_wants");
    person.answers(&wants, &[]);
    let name = Code::read(&code).expect("a code").name;
    assert_eq!(plain(&app.pairing("failed")["text"]), format!("{name} said no."));
    assert_eq!(person.hears("phone_code_end")["why"], "used");
    assert!(home.kept().is_empty() && !app.folder.path().join("engine/paired.json").exists());
    // The code was good once.
    app.reads(&code);
    assert!(plain(&app.pairing("failed")["text"]).contains("Make a new one"));
}

/// At the address of the code another computer answers, itself a real one that waits for phones: it is told nothing. And
/// one whose key was made anew is not the one the phone was paired with.
#[test]
fn a_computer_with_another_key_at_that_address_is_told_nothing() {
    let (right, other) = (Home::on(), Home::on());
    let way = Way::to(other.port());
    let mut person = Person::at(&right);
    let mut others = Person::at(&other);
    others.code();
    let app = App::new("Pixel 8");
    app.reads(&by_way_of(&person.code(), way.port));
    assert!(plain(&app.pairing("failed")["text"]).contains("Nothing was sent to it."));
    assert_eq!(way.came(), 1);
    // On the network: what begins TLS, and one short word that it ended. A hello of the phone's would be longer.
    let sent = held(&way.seen).sent.clone();
    let mut at = 0;
    while at + 5 <= sent.len() {
        let long = usize::from(u16::from_be_bytes([sent[at + 3], sent[at + 4]]));
        assert!(sent[at] != 23 || long < 32, "{long} bytes were said under the key");
        at += 5 + long;
    }
    assert!(other.kept().is_empty() && right.kept().is_empty());

    // Paired, and then the computer makes itself a new key: every phone is taken away by it.
    let app = App::paired(&right, "Tablet", &LOOK);
    // Before it goes: the app dials by itself, and says how it stands once.
    app.shell.forget();
    right.kill();
    right.says(&["remove", "--all"]);
    right.says(&["on"]);
    app.shell.front(&app.engine, true);
    let state = app.shell.page(|m| m["top"].as_str().is_some_and(|t| t.contains("another computer answers")));
    assert!(plain(&state["top"]).ends_with("Nothing was sent to it."), "{state}");
    assert_eq!((state["can"].clone(), state["rights"].clone()), (json!([]), json!([])));
    // It is not the one that was paired, so it cannot take anything away either.
    assert!(app.folder.path().join("engine/paired.json").exists());
    assert_eq!(state["computer"]["known"], true, "{state}");
}

/// "Close" on the six digits: the question on the computer goes away with it, and its code is worth nothing any more.
#[test]
fn closing_the_six_digits_takes_the_question_off_the_computer_and_uses_the_code_up() {
    let home = Home::on();
    let mut person = Person::at(&home);
    let code = person.code();
    let app = App::new("Pixel 8");
    app.reads(&code);
    app.pairing("waits");
    let wants = person.hears("phone_wants");
    app.shell.forget();
    app.says(json!({"type": "shell_pairing_end"}));
    assert_eq!(person.hears("phone_wants_end")["number"], wants["number"]);
    // Pressed too late, and the code read once more: neither lets it in.
    person.answers(&wants, &ALL);
    person.hears("phone_error");
    assert!(!app.shell.shells().iter().any(|m| m["type"] == "show_pairing"), "the digits do not come back");
    app.reads(&code);
    assert!(plain(&app.pairing("failed")["text"]).contains("used or too old"));
    assert!(home.kept().is_empty() && !app.folder.path().join("engine/paired.json").exists());
    let code = person.code();
    app.pairs(&mut person, &code, &LOOK);
}

/// The code of `code-arena phone add --again`, for a phone that is paired: it asks nobody and pairs nobody.
#[test]
fn the_code_of_the_present_addresses_is_taken_by_a_paired_phone_and_by_no_other() {
    let home = Home::on();
    let app = App::paired(&home, "Pixel 8", &LOOK);
    let mut person = Person::at(&home);
    person.says(json!({"type": "phone_code", "again": true}));
    let code = person.hears("phone_code")["text"].as_str().expect("text").to_string();
    app.shell.forget();
    app.says(json!({"type": "shell_code", "text": code}));
    assert!(plain(&app.pairing("paired")["text"]).contains("present addresses"));
    let other = App::new("Tablet");
    other.says(json!({"type": "shell_code", "text": code}));
    assert!(plain(&other.pairing("failed")["text"]).contains("not paired with"));
    for phone in [&app, &other] {
        assert!(!phone.shell.shells().iter().any(|m| m["type"] == "show_sheet"), "nobody is asked");
    }
    assert_eq!(home.kept().len(), 1);
    app.shell.front(&app.engine, true);
    home.here(1);
}

/// A phone that was lost is taken away at the computer while it is switched off. As soon as somebody opens the app at a
/// place from where it reaches the computer, the computer's own answer at the door takes everything off it, and the page
/// is told why. A process that was only stopped, or that refuses a phone for another reason, takes nothing.
#[test]
fn a_phone_taken_away_while_it_was_off_keeps_nothing_once_it_reaches_the_computer() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &LOOK);
    app.lists(&row(&id));
    app.read_there(&row(&id));
    // Off, and the computer away: opened then it shows what it kept.
    let App { engine, shell, name, folder } = app;
    drop((engine, shell));
    home.kill();
    let app = App::on(&name, folder);
    app.away();
    assert_eq!(texts(&app.thread(&row(&id), Value::Null)), ["The basket", "It is well."]);
    let App { engine, shell, name, folder } = app;
    drop((engine, shell));
    home.says(&["on"]);
    home.says(&["remove", "Pixel 8"]);
    assert!(home.kept().is_empty());

    let app = App::on(&name, folder);
    let gone = app.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    assert_eq!((&gone["computers"], &gone["rights"]), (&json!([]), &json!([])), "{gone}");
    let note = app.shell.page(|m| m["type"] == "app_note" && m["text"].as_str().is_some_and(|t| t.contains("removed")));
    assert!(plain(&note["text"]).contains("Everything kept of it was taken off this phone"), "{note}");
    assert_eq!(app.asks(json!({"type": "phone_list"}))["rows"], json!([]));
    assert!(!app.keeps("The basket") && !app.keeps("It is well."));
    // The next start knows of no computer at all, and does not say it once more.
    let app = app.again();
    let first = app.shell.page(is("app_state"));
    assert_eq!(first["computer"]["known"], false, "{first}");
    app.asks(json!({"type": "phone_list"}));
    assert!(!app.shell.pages().iter().any(is("app_note")), "{:?}", app.shell.pages());
}

// ---- what is read ----

#[test]
fn the_list_comes_in_parts_and_each_change_of_it_by_itself() {
    let home = Home::on();
    let all: Vec<String> = (0..130).map(|n| row(&home.session(&format!("Question {n}"), "Yes."))).collect();
    let app = App::paired(&home, "Pixel 8", &LOOK);
    let first = app.lists(&all[129]);
    // In parts until there is no more: each session once.
    let mut seen: Vec<String> = Vec::new();
    let mut part = wait("the list from the computer", || {
        let part = app.asks(json!({"type": "phone_list"}));
        (part["old"] != true && part["rows"].as_array().is_some_and(|r| !r.is_empty())).then_some(part)
    });
    loop {
        seen.extend(part["rows"].as_array().expect("rows").iter().map(|r| r["row"].as_str().expect("row").to_string()));
        let Some(after) = part["after"].as_str() else { break };
        part = app.asks(json!({"type": "phone_list", "after": after}));
    }
    assert_eq!((seen.len(), seen.iter().collect::<BTreeSet<_>>()), (130, all.iter().collect()), "{first}");

    // Another program of the person's writes: the phone hears of it without asking.
    app.shell.forget();
    let new = row(&home.session("Is the shop open on Sunday?", "It is not."));
    let change = app.lists(&new);
    assert_eq!(
        (&change["part"], &find(&change, &new).expect("row")["title"]),
        (&json!("change"), &json!("Is the shop open on Sunday?"))
    );
    let was = find(&change, &new).expect("row")["updated"].as_i64().expect("time");
    app.shell.forget();
    let store = home.store();
    let session = new.strip_prefix("s:").expect("a session");
    turn(&store, session, "And on Monday?", "From nine.");
    let change = app.shell.page(|m| {
        m["type"] == "phone_list" && find(m, &new).is_some_and(|r| r["updated"].as_i64().is_some_and(|u| u >= was))
    });
    assert_eq!(change["part"], "change");
    assert_eq!(texts(&app.read_there(&new)).last().map(String::as_str), Some("From nine."));
}

#[test]
fn a_thread_is_read_page_by_page_to_its_beginning() {
    let home = Home::on();
    let id = home.session("Question 0", "Answer 0");
    let store = home.store();
    for n in 1..25 {
        turn(&store, &id, &format!("Question {n}"), &format!("Answer {n}"));
    }
    let app = App::paired(&home, "Pixel 8", &LOOK);
    app.lists(&row(&id));
    let mut thread = app.read_there(&row(&id));
    assert_eq!((&thread["title"], &thread["folder"]), (&json!("Question 0"), &json!("/home/sara/shop")));
    let (mut all, mut pages) = (texts(&thread), 1);
    while let Some(before) = thread["before"].as_str() {
        thread = app.thread(&row(&id), json!(before));
        assert_eq!(thread["way"], "computer", "{thread}");
        all.splice(0..0, texts(&thread));
        pages += 1;
    }
    let wanted: Vec<String> = (0..25).flat_map(|n| [format!("Question {n}"), format!("Answer {n}")]).collect();
    assert_eq!((all, pages), (wanted, 3));
}

/// Turns longer than a page of the protocol's together: each page fits the line and the engine's reading of it, every
/// letter twice as long on the way, and nothing between two of them is missing.
#[test]
fn a_thread_of_the_longest_pages_comes_whole() {
    let home = Home::on();
    let long = |n: usize| format!("{n} {}", "\"\\".repeat(60_000));
    let id = home.session("Question 0", &long(0));
    let store = home.store();
    for n in 1..9 {
        turn(&store, &id, &format!("Question {n}"), &long(n));
    }
    let app = App::paired(&home, "Pixel 8", &LOOK);
    app.lists(&row(&id));
    let mut thread = app.read_there(&row(&id));
    let (mut all, mut pages) = (texts(&thread), 1);
    while let Some(before) = thread["before"].as_str() {
        thread = app.thread(&row(&id), json!(before));
        assert_eq!((&thread["way"], &thread["error"]), (&json!("computer"), &Value::Null));
        all.splice(0..0, texts(&thread));
        pages += 1;
    }
    let wanted: Vec<String> = (0..9).flat_map(|n| [format!("Question {n}"), long(n)]).collect();
    assert!(all == wanted, "{:?}", all.iter().map(String::len).collect::<Vec<_>>());
    assert!(pages > 1);
    home.here(1);
}

#[test]
fn a_search_finds_titles_and_texts_and_opens_the_thread_at_its_place() {
    let home = Home::on();
    let title = home.session("The coupon is wrong", "I look.");
    let text = home.session("The basket", "It is well.");
    let store = home.store();
    turn(&store, &text, "And now?", "The coupon was taken off twice.");
    for n in 0..20 {
        turn(&store, &text, &format!("Later {n}"), "Yes.");
    }
    home.session("The door", "It is open.");
    let app = App::paired(&home, "Pixel 8", &LOOK);
    app.lists(&row(&text));
    let found = wait("a search on the computer", || {
        Some(app.asks(json!({"type": "phone_find", "words": "coupon"}))).filter(|f| f["way"] == "computer")
    });
    assert_eq!(found["error"], Value::Null, "{found}");
    let hits = found["hits"].as_array().expect("hits");
    assert_eq!(hits[0]["row"], row(&title), "titles first: {found}");
    let hit = hits.iter().find(|h| h["row"] == row(&text)).expect("found in the text");
    assert!(hit["text"].as_str().expect("text").contains("coupon"), "{hit}");
    assert_eq!((hits.len(), &hit["title"]), (3, &json!("The basket")), "a title is a first message too: {found}");
    let thread = app.thread(&row(&text), hit["before"].clone());
    assert_eq!(texts(&thread).last().map(String::as_str), Some("The coupon was taken off twice."), "{thread}");
    let none = app.asks(json!({"type": "phone_find", "words": "zebra"}));
    assert_eq!((&none["hits"], &none["error"]), (&json!([]), &Value::Null), "{none}");
}

// ---- what is not allowed, and what is not there yet ----

#[test]
fn a_phone_that_may_only_look_is_told_so_in_words_when_it_writes() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &LOOK);
    app.lists(&row(&id));
    let send = json!({"type": "phone_send", "row": row(&id), "text": "Go on", "key": "k1", "when": "now"});
    let note = app.asks(send);
    assert_eq!((&note["type"], &note["of"], &note["key"]), (&json!("app_note"), &json!("phone_send"), &json!("k1")));
    assert!(plain(&note["text"]).contains("does not allow this phone to do that"), "{note}");
    // Nothing of it reached the session, and nothing of it goes off later.
    assert_eq!(texts(&app.read_there(&row(&id))), ["The basket", "It is well."]);
    // The computer gives it more, and it is told at once.
    app.shell.forget();
    let mut person = Person::at(&home);
    person.says(json!({"type": "phone_rights", "id": app.id(), "rights": ALL}));
    app.shell.page(|m| m["type"] == "app_state" && m["rights"] == json!(ALL));
}

/// Rights taken back while the phone is connected hold for the very next thing it says, and after it came anew.
#[test]
fn rights_taken_back_while_the_phone_is_connected_hold_at_once() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &ALL);
    app.lists(&row(&id));
    let send = |key: &str| json!({"type": "phone_send", "row": row(&id), "text": "Go on", "key": key, "when": "now"});
    // With its right to work the words are let through, as far as a session goes that this phone does not follow.
    assert!(plain(&app.asks(send("k1"))["text"]).contains("Open it again"));
    app.shell.forget();
    let mut person = Person::at(&home);
    person.says(json!({"type": "phone_rights", "id": app.id(), "rights": LOOK}));
    let state = app.shell.page(|m| m["type"] == "app_state" && m["rights"] == json!(LOOK));
    assert_eq!(state["can"], json!(CAN), "{state}");
    let note = app.asks(send("k2"));
    assert!(plain(&note["text"]).contains("does not allow this phone to do that"), "{note}");
    assert_eq!(home.status()["process"]["here"], 1, "the same line");
    let app = app.again();
    assert_eq!(app.up()["rights"], json!(LOOK));
    assert!(plain(&app.asks(send("k3"))["text"]).contains("does not allow this phone to do that"));
}

/// The longest line the page may say, and the longest words, each letter of them six bytes on the way: the computer
/// takes both, answers both, and the line lives.
#[test]
fn the_longest_line_and_the_longest_words_of_the_page_are_taken_by_the_computer() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &ALL);
    app.lists(&row(&id));
    let not_open = "This chat is not open on the phone any more. Open it again.";
    let picked = vec!["x".repeat(512); 20];
    let answer = |text: usize| json!({"picked": picked, "text": "y".repeat(text)});
    let with = |last: usize| {
        let mut answers = vec![answer(16 * 1024); 19];
        answers.push(answer(last));
        json!({"type": "question_answer", "n": 77, "row": row(&id), "id": 1, "answers": answers}).to_string()
    };
    let line = with(limits::LINE_TO_ENGINE - with(0).len());
    assert_eq!(line.len(), limits::LINE_TO_ENGINE);
    app.engine.page(line.as_bytes());
    let note = app.shell.page(|m| m["n"] == 77);
    assert_eq!(
        (&note["type"], &note["of"], plain(&note["text"])),
        (&json!("app_note"), &json!("question_answer"), not_open)
    );

    let words = "\u{1}".repeat(limits::TEXT);
    let note = app.asks(json!({"type": "phone_send", "row": row(&id), "text": words, "key": "k1", "when": "now"}));
    assert_eq!((&note["of"], &note["key"], plain(&note["text"])), (&json!("phone_send"), &json!("k1"), not_open));
    // One letter more is not sent at all, and that is said.
    let more = format!("{words}a");
    let note = app.asks(json!({"type": "phone_send", "row": row(&id), "text": more, "key": "k2", "when": "now"}));
    assert_eq!((plain(&note["text"]), &note["key"]), (ca_phone::words::TOO_LONG, &json!("k2")), "{note}");
    assert_eq!(home.status()["process"]["here"], 1, "the same line");
    assert_eq!(texts(&app.read_there(&row(&id))), ["The basket", "It is well."]);
}

/// Everything the page can say is answered: by its own answer, or in a sentence, never with silence, a word of the
/// protocol's or a line that ends.
#[test]
fn whatever_the_page_says_is_answered_and_what_is_not_done_in_plain_words() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &ALL);
    app.lists(&row(&id));
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phone");
    let mut tried = BTreeSet::new();
    for file in std::fs::read_dir(examples).expect("the examples") {
        let text = std::fs::read_to_string(file.expect("a file").path()).expect("read");
        // Files of other kinds lie beside them.
        for v in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            let mut m = v["m"].clone();
            let kind = m["type"].as_str().unwrap_or_default().to_string();
            if v["way"] != "page>engine" || !names::PAGE_PASSES.contains(&kind.as_str()) {
                continue;
            }
            if m["row"].is_string() {
                m["row"] = json!(row(&id));
            }
            let a = app.asks(m);
            if a["type"] == "app_note" {
                assert_eq!(a["of"], json!(kind), "{a}");
                assert!(!plain(&a["text"]).contains("cannot do this yet"), "{kind}: {a}");
            } else {
                assert_eq!(a["type"], json!(kind), "{a}");
            }
            tried.insert(kind);
        }
    }
    let wanted: BTreeSet<String> = names::PAGE_PASSES.iter().map(|n| n.to_string()).collect();
    assert_eq!(tried, wanted);
    // The line lived through all of it.
    assert_eq!(home.status()["process"]["here"], 1);
    assert_eq!(texts(&app.read_there(&row(&id))), ["The basket", "It is well."]);
}

// ---- a line that ends ----

#[test]
fn a_line_cut_in_the_middle_of_an_answer_comes_back_by_itself_and_the_answer_is_whole_then() {
    let home = Home::on();
    let long = ["The coupon was taken off twice."; 4000].join(" ");
    let id = home.session("The basket", &long);
    let way = Way::to(home.port());
    let (app, mut person) = (App::new("Pixel 8"), Person::at(&home));
    let code = by_way_of(&person.code(), way.port);
    app.pairs(&mut person, &code, &LOOK);
    app.lists(&row(&id));
    // The newest threads are fetched by themselves: that is over once this one is kept.
    app.read_there(&row(&id));
    app.shell.forget();
    way.cut_after(20_000);
    let cut = app.thread(&row(&id), Value::Null);
    // Nothing half is shown: what is read is the kept copy, whole, and it says that it is one.
    assert_eq!((&cut["way"], texts(&cut).last()), (&json!("kept"), Some(&long)));
    app.away();
    // It dials again by itself, by the address the computer gave.
    app.up();
    assert_eq!(way.came(), 1);
    let whole = app.read_there(&row(&id));
    assert_eq!(texts(&whole).last(), Some(&long));
    home.here(1);
}

#[test]
fn with_the_process_stopped_the_kept_copy_is_shown_with_its_time_and_started_again_the_phone_is_back() {
    let begun = now();
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let app = App::paired(&home, "Pixel 8", &LOOK);
    let port = home.port();
    app.lists(&row(&id));
    app.read_there(&row(&id));
    let read = now();
    app.shell.forget();
    home.kill();
    let state = app.away();
    assert!(plain(&state["top"]).contains("is away since"), "{state}");
    assert!((begun..=now()).contains(&state["computer"]["since"].as_i64().expect("since")));
    let kept = app.thread(&row(&id), Value::Null);
    assert_eq!((&kept["way"], texts(&kept)), (&json!("kept"), vec!["The basket".to_string(), "It is well.".into()]));
    let at = kept["at"].as_i64().expect("its time");
    assert!((begun..=read).contains(&at), "when it was read, not when it is shown: {begun} {at} {read}");
    let list = app.asks(json!({"type": "phone_list"}));
    assert_eq!((&list["old"], &find(&list, &row(&id)).expect("kept")["way"]), (&json!(true), &json!("kept")), "{list}");
    let found = app.asks(json!({"type": "phone_find", "words": "basket"}));
    assert_eq!((&found["way"], &found["error"]), (&json!("kept"), &json!(words::ONLY_KEPT)));
    let sent = app.asks(json!({"type": "phone_send", "row": row(&id), "text": "Hi", "key": "k", "when": "now"}));
    assert!(plain(&sent["text"]).ends_with("is away: this was not sent."), "{sent}");

    // Meanwhile somebody works at the computer; then the process is there again, at the port the phone knows.
    turn(&home.store(), &id, "And now?", "Still well.");
    app.shell.forget();
    home.says(&["on"]);
    assert_eq!(home.port(), port);
    app.shell.front(&app.engine, true);
    app.up();
    assert_eq!(texts(&app.read_there(&row(&id))).last().map(String::as_str), Some("Still well."));

    // Switched off by the person it is said as that, and not as an absence; on again, the phone comes back.
    app.shell.forget();
    home.says(&["off"]);
    assert!(plain(&app.away()["top"]).contains("Phones are switched off on"));
    app.shell.forget();
    home.says(&["on"]);
    app.shell.front(&app.engine, true);
    app.up();
}

/// The program `built` under another name. A process of its own writes it: open for writing in this one, it would be so in
/// whatever another test starts at that moment too, and on Linux a file somebody writes to cannot be run.
fn copied(built: &str, to: &Path) {
    if cfg!(windows) {
        std::fs::copy(built, to).expect("copied");
    } else {
        assert!(Command::new("cp").arg(built).arg(to).status().expect("cp runs").success());
    }
}

#[test]
fn a_program_put_in_the_place_of_the_one_that_runs_takes_over_and_the_phone_is_back_by_itself() {
    let mut home = Home::new();
    let id = home.session("The basket", "It is well.");
    let program = home.dir.path().join(if cfg!(windows) { "own.exe" } else { "own" });
    let built = env!("CARGO_BIN_EXE_code-arena");
    copied(built, &program);
    home.program = program.clone();
    home.says(&["on"]);
    let app = App::paired(&home, "Pixel 8", &LOOK);
    let pid = home.instance().expect("there")["pid"].clone();
    // As an update does it: beside it, then over it. On Windows the one that runs is moved out of the way.
    let newer = home.dir.path().join("newer");
    copied(built, &newer);
    // Windows alone wants it open for writing to give it another time.
    let file = std::fs::File::options().read(true).append(cfg!(windows)).open(&newer).expect("opened");
    file.set_modified(SystemTime::now() + Duration::from_secs(3600)).expect("another time");
    drop(file);
    if cfg!(windows) {
        std::fs::rename(&program, home.dir.path().join("old.exe")).expect("moved away");
    }
    std::fs::rename(&newer, &program).expect("in its place");
    app.shell.forget();
    // It looks when it is spoken to, else once a minute.
    let _ = home.phone(&["status"]);
    wait("the newer one is there", || home.instance().filter(|i| i["pid"] != pid));
    home.here(1);
    assert_eq!(texts(&app.read_there(&row(&id))), ["The basket", "It is well."]);
    let state = app.asks(json!({"type": "phone_list"}));
    assert_ne!(state["old"], true, "{state}");
}

// ---- several phones ----

#[test]
fn two_phones_are_served_at_once_each_by_its_own_rights_and_one_taken_away_is_out_at_once() {
    let home = Home::on();
    let id = home.session("The basket", "It is well.");
    let port = home.port();
    let (one, two) = (App::paired(&home, "Pixel 8", &LOOK), App::paired(&home, "Tablet", &ALL));
    assert_eq!((one.up()["rights"].clone(), two.up()["rights"].clone()), (json!(["look"]), json!(ALL)));
    home.here(2);
    for app in [&one, &two] {
        app.lists(&row(&id));
        app.read_there(&row(&id));
        app.shell.forget();
    }
    let new = row(&home.session("Is the shop open on Sunday?", "It is not."));
    for app in [&one, &two] {
        assert_eq!(app.lists(&new)["part"], "change");
        app.shell.forget();
    }

    home.says(&["remove", "Pixel 8"]);
    // It is told so on its line, and nothing it had read of that computer is on it any more.
    let state = one.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    assert_eq!((&state["can"], &state["rights"], &state["computers"]), (&json!([]), &json!([]), &json!([])));
    let note = one.shell.page(|m| m["type"] == "app_note" && m["text"].as_str().is_some_and(|t| t.contains("removed")));
    assert!(plain(&note["text"]).contains("Everything kept of it was taken off this phone"), "{note}");
    let gone = one.thread(&row(&id), Value::Null);
    assert_eq!((texts(&gone), &gone["error"]), (vec![], &json!(words::NOT_KEPT_HERE)), "{gone}");
    assert_eq!(one.asks(json!({"type": "phone_list"}))["rows"], json!([]));
    assert!(!one.keeps("The basket") && !one.keeps("It is well.") && !one.keeps("Is the shop open"));
    let later = row(&home.session("What is the till's code?", "It is on the note."));
    assert_eq!(two.lists(&later)["part"], "change");
    assert!(!one.shell.pages().iter().any(|m| find(m, &later).is_some()));
    let kept = home.kept();
    assert_eq!((kept.len(), &kept[0]["name"]), (1, &json!("Tablet")));
    // The person comes back to it: it knows of no computer to dial. The other phone is served on, with all it has.
    one.shell.forget();
    one.shell.front(&one.engine, true);
    home.here(1);
    assert_eq!(two.read_there(&row(&id))["title"], "The basket");

    // It does not dial any more. Somebody else listens at the port now and would see it. This can only be waited for:
    // it can miss a fault and cannot invent one.
    home.says(&["off"]);
    drop(two);
    let door = wait("the port is free", || TcpListener::bind(("127.0.0.1", port)).ok());
    door.set_nonblocking(true).expect("asked, not waited for");
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        assert!(door.accept().is_err(), "it dialled");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(door);

    // Paired anew it is a phone as any.
    home.says(&["on"]);
    let mut person = Person::at(&home);
    let code = person.code();
    one.pairs(&mut person, &code, &LOOK);
    one.lists(&row(&id));
}
