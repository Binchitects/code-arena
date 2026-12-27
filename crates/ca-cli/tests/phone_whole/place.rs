//! What the tests of the whole way stand on: a computer of its own with the program as it ships, its phone process and
//! its sessions; the app's own engine with the stand-in shell; a phone that speaks on the wire itself; and a model that
//! answers when the test says what. The model alone is played.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ca_llm::Message;
use ca_phone::Engine;
use ca_phone::wire::code::Code;
use ca_session::Store;
use serde_json::{Value, json};

#[path = "../../../ca-phone/tests/stand_in/shell.rs"]
pub mod shell;
use shell::StandIn;

/// What a wait for something that must come gives up after: never what a test measures. A session's program may take a
/// minute and a half to begin, by the protocol.
pub const LONG: Duration = Duration::from_secs(120);
pub const ALL: [&str; 3] = ["look", "answer", "work"];

#[track_caller]
pub fn wait<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LONG;
    loop {
        if let Some(found) = is() {
            return found;
        }
        assert!(Instant::now() < end, "{what}: it did not come");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn row(session: &str) -> String {
    format!("s:{session}")
}

pub struct Kill(pub std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---- a model the test answers for ----

/// A request to the model, answered when the test says what.
pub struct Asked {
    pub body: Value,
    answer: Sender<String>,
}

impl Asked {
    fn all(&self) -> Vec<Value> {
        self.body["messages"].as_array().cloned().unwrap_or_default()
    }

    /// The last words of the person in it.
    pub fn words(&self) -> String {
        let all = self.all();
        let last = all.iter().rev().find(|m| m["role"] == "user").expect("a question");
        match &last["content"] {
            Value::String(s) => s.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect(),
        }
    }

    /// What the last call gave.
    pub fn result(&self) -> String {
        let all = self.all();
        let last = all.iter().rev().find(|m| m["role"] == "tool").expect("a call's result");
        last["content"].as_str().map_or_else(|| last["content"].to_string(), str::to_string)
    }

    fn event(&self, delta: &Value, ends: Option<&str>) {
        let event = json!({"choices": [{"delta": delta, "finish_reason": ends}]});
        let _ = self.answer.send(format!("data: {event}\n\n"));
    }

    /// The next words of the answer, which goes on.
    pub fn begins(&self, words: &str) {
        self.event(&json!({"content": words}), None);
    }

    pub fn says(self, words: &str) {
        self.event(&json!({"content": words}), Some("stop"));
        let _ = self.answer.send("data: [DONE]\n\n".into());
    }

    pub fn calls(self, tool: &str, arguments: &Value) {
        let call = json!({"index": 0, "id": "c1", "function": {"name": tool, "arguments": arguments.to_string()}});
        self.event(&json!({"tool_calls": [call]}), Some("tool_calls"));
        let _ = self.answer.send("data: [DONE]\n\n".into());
    }

    /// A command, which asks for a yes in the mode every session here has.
    pub fn runs(self, command: &str) {
        self.calls("run_shell", &json!({"command": command}));
    }
}

fn answered(stream: TcpStream, tx: &Sender<Asked>) -> Option<()> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut length = 0;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).is_err() || h.trim().is_empty() {
            break;
        }
        if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    let mut s = r.into_inner();
    if line.contains("/chat/completions") {
        let (answer, said) = channel();
        tx.send(Asked { body: serde_json::from_slice(&body).unwrap_or_default(), answer }).ok()?;
        // The answer's length is not said: it is over when the line is.
        write!(s, "HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").ok()?;
        while let Ok(piece) = said.recv() {
            s.write_all(piece.as_bytes()).ok()?;
        }
        // Said, not only let go of: a program that a test began meanwhile may hold the line too, on Windows.
        return s.shutdown(Shutdown::Write).ok();
    }
    let (code, text) = if line.contains("/v1/models") {
        (200, json!({"data": [{"id": "qwen"}]}).to_string())
    } else {
        (404, "{}".into())
    };
    let kind = "content-type: application/json";
    write!(s, "HTTP/1.1 {code} X\r\n{kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len()).ok()
}

fn model() -> (String, Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let tx = tx.clone();
            std::thread::spawn(move || answered(stream, &tx));
        }
    });
    (url, rx)
}

// ---- the computer ----

/// The process `pid` ended with no word to it.
fn ended(pid: u64) -> std::io::Result<Output> {
    let kill = if cfg!(windows) { format!("taskkill /F /PID {pid}") } else { format!("kill -9 {pid}") };
    let (shell, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
    Command::new(shell).args([flag, &kill]).output()
}

/// A computer of its own: its settings, its sessions, a folder the person trusts, and the process that answers phones.
pub struct Place {
    pub home: tempfile::TempDir,
    pub folder: tempfile::TempDir,
    /// The program: as it was built, or a copy that a test replaces.
    pub program: PathBuf,
    gateway: String,
    model: Receiver<Asked>,
}

impl Drop for Place {
    fn drop(&mut self) {
        // The process ends by its own word; one that hangs is not left behind either.
        let pid = self.pid();
        let _ = self.command().args(["phone", "off"]).stdin(Stdio::null()).output();
        if let Some(pid) = pid.filter(|p| self.pid() == Some(*p)) {
            let _ = ended(pid);
        }
    }
}

impl Place {
    /// With phones switched on, and the process there.
    pub fn on() -> Place {
        let p = Place::off();
        p.phone(&["on"]);
        p
    }

    pub fn off() -> Place {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "memory.autoCapture": false, "tools.sandbox": "off", "plan.secondReading": false, "agent.mode": "ask",
            "phone.atLogin": false, "phone.listen": ["127.0.0.1"]});
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
        let folder = tempfile::tempdir().expect("folder");
        let root = std::fs::canonicalize(folder.path()).expect("real");
        let data = home.path().join("data");
        std::fs::create_dir_all(&data).expect("data");
        let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
        std::fs::write(data.join("trust.json"), trust).expect("trust");
        let (gateway, model) = model();
        Place { home, folder, program: env!("CARGO_BIN_EXE_code-arena").into(), gateway, model }
    }

    /// The program with the model of this test. What it starts has the same: the process that answers phones is given it
    /// by whoever starts it, and gives it to its sessions' programs.
    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("CODE_ARENA_HOME", self.home.path().display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", self.gateway.clone()),
            ("ARENA_MODEL", "qwen".into()),
        ]
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.current_dir(self.folder.path()).env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE").envs(self.env());
        c
    }

    /// `code-arena phone ...`, which has to work: what it says.
    #[track_caller]
    pub fn phone(&self, args: &[&str]) -> String {
        let out = self.command().arg("phone").args(args).stdin(Stdio::null()).output().expect("runs");
        assert!(out.status.success(), "{args:?}: {out:?}\n{}", self.log());
        String::from_utf8(out.stdout).expect("words")
    }

    /// The program copied there. On Linux by `cp`: a test beside this one that starts a program meanwhile would hold a
    /// file this process wrote open for a moment, and one held open for writing cannot be started.
    pub fn copied(&self, name: &str) -> PathBuf {
        let (built, to) = (env!("CARGO_BIN_EXE_code-arena"), self.home.path().join(name));
        if cfg!(windows) {
            std::fs::copy(built, &to).expect("copied");
        } else {
            assert!(Command::new("cp").arg(built).arg(&to).status().expect("cp runs").success());
        }
        to
    }

    pub fn status(&self) -> Value {
        serde_json::from_str(&self.phone(&["status", "--json"])).expect("json")
    }

    pub fn instance(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.home.path().join("data/phone.instance")).ok()?).ok()
    }

    pub fn pid(&self) -> Option<u64> {
        self.instance()?["pid"].as_u64()
    }

    /// The process gone from one moment to the next, as with a computer that lost its current.
    pub fn kill(&self) {
        assert!(ended(self.pid().expect("it is there")).expect("runs").status.success());
    }

    pub fn port(&self) -> u16 {
        u16::try_from(self.status()["process"]["port"].as_u64().expect("a port")).expect("a port")
    }

    /// The setting written as an editor would, with no word to the process.
    pub fn sets(&self, key: &str, to: Value) {
        let file = self.home.path().join("config/settings.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
        v[key] = to;
        std::fs::write(&file, v.to_string()).expect("written");
    }

    pub fn store(&self) -> Store {
        Store::open(&self.home.path().join("data/sessions.db")).expect("store")
    }

    /// The trusted folder as the program names it.
    pub fn root(&self) -> String {
        std::fs::canonicalize(self.folder.path()).expect("real").display().to_string()
    }

    /// A session nobody has open, begun with these words, which are its title, and answered.
    pub fn session(&self, asked: &str, answer: &str) -> String {
        let store = self.store();
        let id = store.create(&self.root(), "qwen", "ask").expect("create");
        let seq = store.append(&id, &Message::user(asked), true).expect("user");
        store.append(&id, &Message::assistant(answer), false).expect("assistant");
        let mut how = serde_json::Map::new();
        how.insert("ended".into(), json!("ok"));
        store.merge_details(&id, seq, &how).expect("ended");
        id
    }

    /// The next request to the model.
    #[track_caller]
    pub fn asked(&self) -> Asked {
        match self.model.recv_timeout(LONG) {
            Ok(a) => a,
            Err(e) => panic!("the model is not asked ({e})\n{}", self.log()),
        }
    }

    #[track_caller]
    pub fn not_asked(&self) {
        if let Ok(a) = self.model.try_recv() {
            panic!("the model was asked: {}", a.words());
        }
    }

    pub fn made(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    pub fn log(&self) -> String {
        let logs = std::fs::read_dir(self.home.path().join("data/logs")).into_iter().flatten().flatten();
        logs.filter_map(|f| std::fs::read_to_string(f.path()).ok()).collect()
    }

    /// A driver over its own pipes, its hello said and heard.
    pub fn driver(&self, client: &str, more: &[&str]) -> Driver {
        let mut c = self.command();
        c.args(["ide", "--stdio", "--client", client, "-C"]).arg(self.folder.path()).args(more);
        let mut child =
            Kill(c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("it runs"));
        let out = BufReader::new(child.0.stdout.take().expect("stdout"));
        let to = child.0.stdin.take().expect("stdin");
        let mut d = Driver::over(child, to, out);
        let hello = d.until(|v| v["type"] == "remote_hello");
        d.say(&json!({"type": "remote_hello", "protocol": hello["protocol"], "version": hello["version"],
            "client": client, "can": []}));
        d
    }

    /// An editor's extension on the folder, which has the session's state.
    pub fn editor(&self) -> Driver {
        let mut d = self.driver("vscode", &[]);
        d.say(&json!({"type": "hello"}));
        let state = d.until(|v| v["type"] == "state");
        d.session = state["session"].as_str().expect("a session").to_string();
        d
    }

    /// A chat in a terminal, and what it shows.
    pub fn terminal(&self, args: &[&str]) -> (ca_pty::Pty, Receiver<String>) {
        let env: Vec<(String, String)> = self.env().into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let folder = self.folder.path().display().to_string();
        let args: Vec<String> =
            ["chat"].iter().chain(args).copied().chain(["-C", &folder]).map(str::to_string).collect();
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
        let pty =
            ca_pty::Pty::spawn_without(program, &args, self.folder.path(), &env, others, 200, 40).expect("a terminal");
        let mut reader = pty.reader().expect("reader");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
        (pty, rx)
    }
}

/// A program with a session open, spoken to over its pipes as an editor's extension does.
pub struct Driver {
    child: Kill,
    to: Option<std::process::ChildStdin>,
    lines: Receiver<Value>,
    /// Lines that came while another was waited for.
    pub before: VecDeque<Value>,
    pub session: String,
}

impl Driver {
    fn over(child: Kill, to: std::process::ChildStdin, from: impl BufRead + Send + 'static) -> Driver {
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in from.lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}"))).is_err() {
                    break;
                }
            }
        });
        Driver { child, to: Some(to), lines, before: VecDeque::new(), session: String::new() }
    }

    pub fn say(&mut self, m: &Value) {
        writeln!(self.to.as_mut().expect("open"), "{m}").expect("written");
    }

    /// The next line that is so, those before it kept for later.
    #[track_caller]
    pub fn until(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        if let Some(at) = self.before.iter().position(&is) {
            return self.before.remove(at).expect("there");
        }
        let end = Instant::now() + LONG;
        loop {
            match self.lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(v) if is(&v) => return v,
                Ok(v) => self.before.push_back(v),
                Err(e) => panic!("it never came ({e}); there came: {:#?}", self.before),
            }
        }
    }

    /// Nothing comes any more, and it ended well.
    #[track_caller]
    pub fn over_now(mut self) {
        let end = Instant::now() + LONG;
        loop {
            match self.lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(v) => self.before.push_back(v),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(e) => panic!("it is still there ({e})"),
            }
        }
        assert!(self.child.0.wait().expect("ended").success());
    }

    /// Its pipes let go: it ends by itself.
    #[track_caller]
    pub fn ends(mut self) {
        drop(self.to.take());
        self.over_now();
    }
}

/// The window's dialog, or `code-arena phone add`: the person at the computer. Or, with `lends`, a program that lends.
pub struct Person(BufReader<TcpStream>);

impl Person {
    /// A line to the process on 127.0.0.1 that begins with `first`; none while nobody answers there.
    pub fn line(p: &Place, mut first: Value) -> Option<Person> {
        let there = p.instance()?;
        let s = TcpStream::connect(("127.0.0.1", u16::try_from(there["port"].as_u64()?).ok()?)).ok()?;
        s.set_read_timeout(Some(LONG)).expect("a limit");
        first["key"] = there["key"].clone();
        let mut person = Person(BufReader::new(s));
        person.says(&first);
        Some(person)
    }

    pub fn at(p: &Place) -> Person {
        let mut person = Person::line(p, json!({"verb": "words"})).expect("it is there");
        assert_eq!(person.read()["ok"], true);
        person
    }

    pub fn says(&mut self, m: &Value) {
        self.0.get_mut().write_all(format!("{m}\n").as_bytes()).expect("said");
    }

    pub fn read(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.0.read_line(&mut line).expect("read") > 0, "the line ended");
        serde_json::from_str(&line).expect("json")
    }

    /// The next message of that name; others meanwhile are passed over.
    pub fn hears(&mut self, name: &str) -> Value {
        loop {
            let m = self.read();
            if m["type"] == name {
                return m;
            }
        }
    }

    pub fn code(&mut self) -> String {
        self.says(&json!({"type": "phone_code"}));
        self.hears("phone_code")["text"].as_str().expect("text").to_string()
    }
}

// ---- the way between them ----

/// A way to the computer that the test has in its hand: it loses what is said on it, and cuts the line.
pub struct Way {
    pub port: u16,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    Phones,
    Computers,
}

#[derive(Default)]
struct Seen {
    /// New lines do not get through.
    shut: bool,
    /// What the phone says is lost on the way, or what the computer says: neither side knows.
    lost: Option<Lost>,
    ends: Vec<TcpStream>,
}

fn held(seen: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Way {
    pub fn to(port: u16) -> Way {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
        let way = Way { port: listener.local_addr().expect("address").port(), seen: Arc::default() };
        let all = way.seen.clone();
        std::thread::spawn(move || {
            for phone in listener.incoming().map_while(Result::ok) {
                let mut seen = held(&all);
                if seen.shut {
                    continue;
                }
                let Ok(computer) = TcpStream::connect(("127.0.0.1", port)) else { continue };
                let two = |s: &TcpStream| (s.try_clone().expect("clone"), s.try_clone().expect("clone"));
                let ((p1, p2), (c1, c2)) = (two(&phone), two(&computer));
                seen.ends.extend([phone, computer]);
                let (up, down) = (all.clone(), all.clone());
                std::thread::spawn(move || carry(p1, c1, || held(&up).lost == Some(Lost::Phones)));
                std::thread::spawn(move || carry(c2, p2, || held(&down).lost == Some(Lost::Computers)));
            }
        });
        way
    }

    /// What one side says from now on is lost, until the line is cut.
    pub fn loses(&self, what: Lost) {
        held(&self.seen).lost = Some(what);
    }

    /// The line cut now; with `shut` nothing comes through until [`Way::opens`].
    pub fn cut(&self, shut: bool) {
        let mut seen = held(&self.seen);
        (seen.shut, seen.lost) = (shut, None);
        for s in seen.ends.drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    pub fn opens(&self) {
        held(&self.seen).shut = false;
    }
}

fn carry(mut from: TcpStream, mut to: TcpStream, lost: impl Fn() -> bool) {
    let mut piece = [0; 4096];
    while let Ok(n) = from.read(&mut piece) {
        if n == 0 || !lost() && to.write_all(&piece[..n]).is_err() {
            break;
        }
    }
    let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
}

// ---- the phone ----

/// The app's engine as it ships, with the stand-in shell.
pub struct App {
    pub engine: Arc<Engine>,
    pub shell: Arc<StandIn>,
    /// What the phone keeps, there as long as it is.
    _folder: tempfile::TempDir,
}

impl App {
    fn new() -> App {
        let folder = tempfile::tempdir().expect("folder");
        let shell = StandIn::kept(folder.path());
        let setup =
            json!({"folder": folder.path().join("engine"), "name": "Pixel 8", "app": "2.13.0", "android": "16"});
        let engine = Arc::new(Engine::start(setup.to_string().as_bytes(), shell.clone()).expect("started"));
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        let app = App { engine, shell, _folder: folder };
        app.page(&json!({"type": "page_ready"}));
        app
    }

    /// Paired by a code's text and allowed as people do it, and connected. `port`: another way to the computer.
    pub fn paired(p: &Place, rights: &[&str], port: Option<u16>) -> App {
        let (app, mut person) = (App::new(), Person::at(p));
        let mut code = Code::read(&person.code()).expect("a code");
        code.port = port.unwrap_or(code.port);
        app.shell.forget();
        app.engine
            .shell(json!({"type": "shell_code", "text": code.text().expect("text")}).to_string().as_bytes(), None);
        let sheet = app.shell.shell(|m| m["type"] == "show_sheet");
        app.shell.press(&app.engine, sheet["sheet"].as_u64().expect("number"), "allow");
        let wants = person.hears("phone_wants");
        person.says(&json!({"type": "phone_allow", "number": wants["number"], "rights": rights}));
        app.up();
        app
    }

    pub fn page(&self, m: &Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    /// The first line for the page since the last [`StandIn::forget`] that is so.
    #[track_caller]
    pub fn told(&self, is: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + LONG;
        loop {
            if let Some(m) = self.shell.pages().into_iter().find(&is) {
                return m;
            }
            assert!(Instant::now() < end, "it did not come. For the page: {:#?}", self.shell.pages());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[track_caller]
    pub fn named(&self, name: &str) -> Value {
        self.told(|m| m["type"] == name)
    }

    /// The same for the shell, by the last line that `of` holds for.
    #[track_caller]
    pub fn drawn(&self, of: impl Fn(&Value) -> bool, is: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + LONG;
        loop {
            if let Some(m) = self.shell.shells().into_iter().rev().find(&of).filter(&is) {
                return m;
            }
            assert!(Instant::now() < end, "it did not come. For the shell: {:#?}", self.shell.shells());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The page asks, and this is the answer: a message of the asked one's name, or a note in words.
    #[track_caller]
    pub fn asks(&self, mut m: Value) -> Value {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);
        let n = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        m["n"] = json!(n);
        self.page(&m);
        self.told(move |m| m["n"] == n)
    }

    /// The page is told that the computer answers.
    #[track_caller]
    pub fn up(&self) -> Value {
        self.told(|m| m["type"] == "app_state" && m["computer"]["away"] == false)
    }

    #[track_caller]
    pub fn away(&self) -> Value {
        self.told(|m| m["type"] == "app_state" && m["computer"]["away"] == true)
    }

    /// The row as the list has it now, asked for until `is` holds for it.
    #[track_caller]
    pub fn listed(&self, row: &str, is: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        let end = Instant::now() + LONG;
        loop {
            let list = self.asks(json!({"type": "phone_list"}));
            let found = list["rows"].as_array().into_iter().flatten().find(|r| r["row"] == row);
            if let Some(found) = found.filter(|r| is(r)) {
                return found.clone();
            }
            last = if found.is_some() { found.cloned().unwrap_or_default() } else { last };
            assert!(Instant::now() < end, "the list has no such row; last: {last}, of {list}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The page opens a row's thread: it can be written in, and its `state` came.
    #[track_caller]
    pub fn follows(&self, row: &str) -> Value {
        self.shell.forget();
        let said = self.asks(json!({"type": "phone_follow", "row": row}));
        assert_eq!((&said["type"], &said["write"]), (&json!("phone_follow"), &json!(true)), "{said}");
        self.told(|m| m["type"] == "state" && m["row"] == row)
    }

    pub fn sends(&self, row: &str, words: &str, key: &str, when: &str) {
        self.page(&json!({"type": "phone_send", "row": row, "text": words, "key": key, "when": when}));
    }

    /// The question's sheet opened from its row, with Allow on it: its number.
    #[track_caller]
    pub fn opens(&self, row: &str, id: &Value) -> u64 {
        self.page(&json!({"type": "page_open", "what": "ask", "row": row, "id": id}));
        let sheet = self.drawn(|m| m["type"] == "show_sheet", |m| m["allow"] == true && m["state"] == "open");
        sheet["sheet"].as_u64().expect("its number")
    }

    pub fn press(&self, sheet: u64, what: &str) {
        self.shell.press(&self.engine, sheet, what);
    }

    /// The last the sheet of that number says of itself is this.
    #[track_caller]
    pub fn sheet(&self, sheet: u64, state: &str) -> Value {
        self.drawn(|m| m["type"] == "show_sheet" && m["sheet"] == sheet, |m| m["state"] == state)
    }
}
