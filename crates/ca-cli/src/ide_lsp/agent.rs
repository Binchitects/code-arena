//! The agent's questions to the language servers the window runs (`ca_tools::code_nav::Navigator`, in the IDE's tool
//! context): where a symbol is defined, who uses it, what it is, and what is wrong in a file or in the project.
//!
//! The servers are the window's: none is started, stopped or set up here. A question is a request of the driver's own
//! among the window's, told apart by its id (`codeArena/agent/N`, which a window may not use): its answer is taken out
//! of what the server says before anything goes to the window, also when it comes too late. A file the window has not
//! open is opened in the server by the driver, as the check after an edit does (`relay::Watch`), and what the driver
//! opened is told again when the file has changed on disk since.
//!
//! It also asks them for changes (`ca_tools::code_change`): what a rename, a file's move or a quick fix would edit. Those
//! edits are only read here, never written, and one of a text that is not the disk's is refused.
//!
//! No question waits longer than [`WAIT`]. A server that ends, hangs, refuses or has only been started is said as why
//! there is no answer, and the tool then answers from the code index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ca_tools::code_change::{Changer, Edits, Fix, No, Piece, Wrote};
use ca_tools::code_nav::{self, About, Found, Navigator, Place, Problem, Said, Severity};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::diagnose::language;
use super::relay::{MOST_TEXT, Servers, Stamp, Told, Watch};

/// How long a question may take, all it waits for together.
pub const WAIT: Duration = Duration::from_secs(5);

/// How long a server that found nothing wrong in a file it was just told of may take to say more: some publish an
/// empty list first.
const SETTLE: Duration = Duration::from_millis(700);

/// How long before a server that was in the middle of a change is asked again.
const AGAIN: Duration = Duration::from_millis(200);

/// What the ids of every request of the driver's begin with.
const DRIVERS: &str = "codeArena/";

/// What the ids of the agent's requests begin with.
const AGENTS: &str = "codeArena/agent/";

/// Whether an id is one of the driver's own requests, which no window may use.
pub fn is_drivers(id: &Value) -> bool {
    id.as_str().is_some_and(|i| i.starts_with(DRIVERS))
}

/// Why a request has no result.
#[derive(Debug, PartialEq, Eq)]
enum Silence {
    /// The server ended.
    Gone,
    Late,
    /// It answered with an error.
    Refused(i64, String),
}

/// The agent's requests of one server's run that are not answered yet.
pub struct Asking {
    to: mpsc::Sender<Option<Value>>,
    next: AtomicU64,
    /// None once the server has ended.
    waiting: Mutex<Option<HashMap<u64, oneshot::Sender<Value>>>>,
}

/// A request that waits: let go of unanswered (late, or the turn was stopped), the server is told that nobody waits.
struct Waiting<'a> {
    asking: &'a Asking,
    id: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.asking.take(self.id).is_some() {
            let params = json!({"id": format!("{AGENTS}{}", self.id)});
            let _ = self.asking.to.send(Some(json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": params})));
        }
    }
}

impl Asking {
    pub fn new(to: mpsc::Sender<Option<Value>>) -> Asking {
        Asking { to, next: AtomicU64::new(1), waiting: Mutex::new(Some(HashMap::new())) }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Option<HashMap<u64, oneshot::Sender<Value>>>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, id: u64) -> Option<oneshot::Sender<Value>> {
        self.waiting().as_mut()?.remove(&id)
    }

    /// The server ended: every request that waits is answered at once, with nothing, and so is each one after.
    pub fn end(&self) {
        *self.waiting() = None;
    }

    /// Whether a server's message is the answer to one of the agent's requests, given to it if that still waits.
    pub fn answered(&self, msg: &Value) -> bool {
        let Some(id) = msg["id"].as_str().filter(|_| msg.get("method").is_none()).and_then(|i| i.strip_prefix(AGENTS))
        else {
            return false;
        };
        if let Some(tx) = id.parse().ok().and_then(|id| self.take(id)) {
            let _ = tx.send(msg.clone());
        }
        true
    }

    async fn ask(&self, method: &str, params: &Value, until: Instant) -> Result<Value, Silence> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match self.waiting().as_mut() {
            Some(w) => w.insert(id, tx),
            None => return Err(Silence::Gone),
        };
        let _here = Waiting { asking: self, id };
        let msg = json!({"jsonrpc": "2.0", "id": format!("{AGENTS}{id}"), "method": method, "params": params});
        let _ = self.to.send(Some(msg));
        let mut answer = match tokio::time::timeout_at(until, rx).await {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => return Err(Silence::Gone),
            Err(_) => return Err(Silence::Late),
        };
        match answer.get("error") {
            Some(e) if !e.is_null() => {
                let why = e["message"].as_str().unwrap_or("an error").split_whitespace().collect::<Vec<_>>().join(" ");
                Err(Silence::Refused(e["code"].as_i64().unwrap_or(0), why.chars().take(200).collect()))
            }
            _ => Ok(answer["result"].take()),
        }
    }
}

/// The work a server says it is at (`$/progress`): it indexes the project, say, and its answers are not whole yet.
#[derive(Default)]
pub struct Busy(Mutex<HashMap<String, (String, String)>>);

/// The most works at once that are followed.
const MOST_WORKS: usize = 64;

impl Busy {
    pub fn said(&self, params: &Value) {
        let (token, value) = (params["token"].to_string(), &params["value"]);
        let mut works = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let far = || {
            let percent = value["percentage"].as_f64().map(|p| format!("{}%", p.round() as i64));
            percent.or_else(|| value["message"].as_str().map(|m| m.chars().take(60).collect())).unwrap_or_default()
        };
        match value["kind"].as_str() {
            Some("begin") if works.len() < MOST_WORKS => {
                let title = value["title"].as_str().unwrap_or("").chars().take(60).collect();
                works.insert(token, (title, far()));
            }
            Some("report") => {
                if let Some(w) = works.get_mut(&token) {
                    let now = far();
                    if !now.is_empty() {
                        w.1 = now;
                    }
                }
            }
            Some("end") => {
                works.remove(&token);
            }
            _ => {}
        }
    }

    /// What it is at, in words: "Indexing 45%". None when it is at rest.
    pub fn now(&self) -> Option<String> {
        let works = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut all: Vec<String> = works.values().map(|(t, far)| format!("{t} {far}").trim().to_string()).collect();
        all.sort();
        all.truncate(3);
        (!all.is_empty()).then(|| all.join(", "))
    }
}

/// The navigator of the IDE: the servers the window started.
pub struct Nav {
    servers: Arc<Servers>,
    wait: Duration,
}

impl std::fmt::Debug for Nav {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Nav")
    }
}

/// A server that can be asked about a file, and the file as it knows it.
struct At {
    name: String,
    watch: Arc<Watch>,
    key: String,
    language: String,
}

impl Nav {
    pub fn new(servers: Arc<Servers>) -> Nav {
        Nav { servers, wait: WAIT }
    }

    #[cfg(all(test, unix))]
    pub fn waiting(mut self, wait: Duration) -> Nav {
        self.wait = wait;
        self
    }

    /// The server for a file, or why there is none.
    fn at(&self, file: &Path) -> Result<At, String> {
        let language = language(file);
        let mut starting = None;
        for (name, watch) in self.servers.watches_named() {
            if !watch.languages.contains(&language) {
                continue;
            }
            if !watch.ready() {
                starting = Some(name);
                continue;
            }
            let key = watch.key(file).ok_or("the file is outside the folder the language servers run in")?;
            return Ok(At { name, watch, key, language });
        }
        Err(match starting {
            Some(name) => format!("{name} is still starting"),
            None => format!("no language server runs for {language} files"),
        })
    }
}

/// The files the driver opened that changed on disk since (a command of the agent's, another program) are told again:
/// a server takes an open document's text for the truth, not the disk's. Those told, but for `asked`: the file a
/// question is about is told by the question itself, which has to know that the server looks at it anew.
async fn refresh(watch: &Watch, asked: Option<&str>) -> Vec<(String, Told)> {
    let mut anew = Vec::new();
    for (key, path, was) in watch.owned() {
        if asked == Some(key.as_str()) {
            continue;
        }
        match stamp(&path).await {
            Some(now) if was == Some(now) => {}
            Some(now) => {
                if let Some(text) = read(&path).await
                    && let Some(told) = watch.tell(&key, &language(&path), &text, Some(now))
                {
                    anew.push((key, told));
                }
            }
            None => watch.forget(&key),
        }
    }
    anew
}

/// What the server published for the text it was told, waited for until `until`. Where it only now looks at the file
/// and finds nothing, a little longer: some publish an empty list first.
async fn newest(watch: &Watch, key: &str, told: &Told, until: Instant) -> Option<Vec<Value>> {
    let (seq, items) = watch.published(key, told, until).await?;
    if !told.fresh || !items.is_empty() {
        return Some(items);
    }
    let more = watch.published(key, &Told { seq, ..*told }, until.min(Instant::now() + SETTLE)).await;
    Some(more.map_or(items, |(_, more)| more))
}

/// A file as it is now, where it is one a server is told of.
async fn stamp(path: &Path) -> Option<Stamp> {
    let m = tokio::fs::metadata(path).await.ok().filter(|m| m.is_file() && m.len() <= MOST_TEXT)?;
    Some((m.len(), m.modified().ok()?))
}

async fn read(path: &Path) -> Option<String> {
    super::relay::text_from(tokio::fs::read(path).await.ok()?)
}

/// A file told to its server, with what is to be known of it.
struct Ready {
    /// The text the server has.
    text: String,
    told: Told,
    /// The window shows another text than the disk has.
    note: Option<String>,
}

impl At {
    async fn ready(&self, file: &Path) -> Result<Ready, String> {
        refresh(&self.watch, Some(&self.key)).await;
        // The time of its change is read before its text: a change between the two is seen the next time.
        let now = stamp(file).await.ok_or("the file is too big for a language server, or is gone")?;
        let disk = read(file).await.ok_or("the file is not UTF-8 text")?;
        let told = match self.watch.open_in_window(&self.key) {
            Some(open) => Err(open),
            // The window may open it between the two looks: it is the window's then.
            None => match self.watch.tell(&self.key, &self.language, &disk, Some(now)) {
                Some(told) => Ok(told),
                None => Err(self.watch.open_in_window(&self.key).ok_or("the window is opening or closing the file")?),
            },
        };
        let (told, shown) = match told {
            // What was published for this very text before is its answer too.
            Ok(told) => return Ok(Ready { text: disk, told, note: None }),
            Err(open) => open,
        };
        let same = |t: &str| t.replace("\r\n", "\n") == disk.replace("\r\n", "\n");
        let note = match &shown {
            Some(t) if same(t) => None,
            Some(_) => Some("The window has changes in this file that are not saved: lines are as it shows them."),
            None => Some("The window may have changes in this file that are not saved, which would move lines."),
        };
        Ok(Ready { text: shown.unwrap_or(disk), told, note: note.map(String::from) })
    }

    fn said<T>(&self, got: T, line: Option<usize>, note: Option<String>) -> Said<T> {
        Said { server: self.name.clone(), busy: self.watch.busy.now(), line, note, got }
    }

    fn silent(&self, why: Silence, wait: Duration) -> String {
        let name = &self.name;
        match why {
            Silence::Gone => format!("{name} ended"),
            Silence::Late => format!("{name} did not answer in {} seconds", wait.as_secs_f32().ceil()),
            Silence::Refused(-32601, _) => format!("{name} does not answer this"),
            Silence::Refused(_, why) => format!("{name} answered with an error: {why}"),
        }
    }
}

#[async_trait::async_trait]
impl Navigator for Nav {
    fn serves(&self, file: &Path) -> bool {
        self.at(file).is_ok()
    }

    async fn symbol(
        &self,
        about: About,
        file: &Path,
        symbol: &str,
        near: Option<usize>,
    ) -> Result<Said<Found>, String> {
        let at = self.at(file)?;
        let until = Instant::now() + self.wait;
        let ready = tokio::time::timeout_at(until, at.ready(file))
            .await
            .map_err(|_| "the file could not be read in time".to_string())??;
        let spot = code_nav::locate(&ready.text, symbol, near).ok_or_else(|| format!("{symbol} is not in the file"))?;
        let uri = at.watch.server_uri(&at.key);
        let mut params =
            json!({"textDocument": {"uri": uri}, "position": {"line": spot.line - 1, "character": spot.units}});
        let method = match about {
            About::Definition => "textDocument/definition",
            About::References => {
                params["context"] = json!({"includeDeclaration": true});
                "textDocument/references"
            }
            About::Hover => "textDocument/hover",
        };
        let result = loop {
            match at.watch.asking.ask(method, &params, until).await {
                Ok(v) => break v,
                // The text changed under it, or it let the question go: asked again while there is time.
                Err(Silence::Refused(-32801 | -32802, _)) if Instant::now() + AGAIN < until => {
                    tokio::time::sleep(AGAIN).await;
                }
                Err(why) => return Err(at.silent(why, self.wait)),
            }
        };
        let found = match about {
            About::Hover => Found::Words(words(&result["contents"])),
            _ => Found::Places(places(&result, &at.watch)),
        };
        Ok(at.said(found, Some(spot.line), ready.note))
    }

    async fn problems(&self, file: Option<&Path>) -> Result<Said<Vec<Problem>>, String> {
        let Some(file) = file else { return self.all_problems().await };
        let at = self.at(file)?;
        let until = Instant::now() + self.wait;
        let mut ready = tokio::time::timeout_at(until, at.ready(file))
            .await
            .map_err(|_| "the file could not be read in time".to_string())??;
        let mut items = newest(&at.watch, &at.key, &ready.told, until).await;
        if items.is_none() && at.watch.ready() {
            items = at.watch.last_published(&at.key);
            let old = "It has not looked at the file's newest text yet.";
            ready.note = Some(ready.note.map_or_else(|| old.to_string(), |n| format!("{n} {old}")));
        }
        match items {
            Some(items) => Ok(at.said(problems(file, &items), None, ready.note)),
            None if !at.watch.ready() => Err(at.silent(Silence::Gone, self.wait)),
            None => Err(at.silent(Silence::Late, self.wait)),
        }
    }

    fn changer(&self) -> Option<&dyn Changer> {
        Some(self)
    }
}

/// How long a server just started may take to say that it indexes the project: before that it seems at rest.
const YOUNG: Duration = Duration::from_millis(1500);

impl At {
    /// Waits until the server is at rest, or the time is up.
    async fn at_rest(&self, until: Instant) {
        while (self.watch.busy.now().is_some() || self.watch.born.elapsed() < YOUNG)
            && self.watch.ready()
            && Instant::now() < until
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The file told to the server for a change of it: one the window shows with another text is refused.
    async fn as_on_disk(&self, file: &Path, until: Instant) -> Result<Ready, No> {
        let late = |_| No::Change("the file could not be read in time".into());
        let ready = tokio::time::timeout_at(until, self.ready(file)).await.map_err(late)?.map_err(No::Change)?;
        match ready.note {
            Some(_) => {
                Err(No::Change("the window has changes in this file that are not saved: they are saved first".into()))
            }
            None => Ok(ready),
        }
    }

    /// Files a change would edit that changed on disk since the server read them (a command, another program): it is told
    /// of them, and the change is to be asked for again (true). Its places would be those of the older texts.
    async fn looks_again(&self, files: impl Iterator<Item = &PathBuf>, until: Instant) -> bool {
        let old = self.watch.stale(&files.cloned().collect::<Vec<_>>());
        if old.is_empty() {
            return false;
        }
        self.watch.files_changed(&old.into_iter().map(|f| (f, 2)).collect::<Vec<_>>());
        tokio::time::sleep(AGAIN).await;
        self.at_rest(until.min(Instant::now() + WAIT)).await;
        true
    }

    async fn change(&self, method: &str, params: &Value, until: Instant, wait: Duration) -> Result<Value, No> {
        loop {
            match self.watch.asking.ask(method, params, until).await {
                Ok(v) => return Ok(v),
                Err(Silence::Refused(-32801 | -32802, _)) if Instant::now() + AGAIN < until => {
                    tokio::time::sleep(AGAIN).await;
                }
                // It cannot do this at all, or is gone: as if there were none.
                Err(why @ (Silence::Gone | Silence::Refused(-32601, _))) => {
                    return Err(No::Server(self.silent(why, wait)));
                }
                Err(why) => return Err(No::Change(self.silent(why, wait))),
            }
        }
    }
}

/// A WorkspaceEdit's pieces by file: refused where it makes or deletes files, or is of a text that is not the one on
/// disk (another version than was told last, or a window's that is not saved).
async fn edits_of(edit: &Value, watch: &Watch) -> Result<Edits, String> {
    let mut out = Edits::default();
    let path = |uri: &Value| {
        let uri = uri.as_str().unwrap_or_default();
        watch.path(uri).ok_or_else(|| format!("the server would change {uri}, which is no file here"))
    };
    let pieces = |v: &Value| -> Result<Vec<Piece>, String> {
        let one = |e: &Value| {
            let at = |k: &str| {
                let p = &e["range"][k];
                Some((p["line"].as_u64()? as usize, p["character"].as_u64()? as usize))
            };
            Some(Piece { start: at("start")?, end: at("end")?, new: e["newText"].as_str()?.to_string() })
        };
        v.as_array()
            .into_iter()
            .flatten()
            .map(one)
            .collect::<Option<_>>()
            .ok_or_else(|| "its edit cannot be read".into())
    };
    if let Some(all) = edit["documentChanges"].as_array() {
        for c in all {
            match c["kind"].as_str() {
                Some("rename") => out.moves.push((path(&c["oldUri"])?, path(&c["newUri"])?)),
                Some(kind) => return Err(format!("the server would {kind} a file, which is not done here")),
                None => {
                    let file = path(&c["textDocument"]["uri"])?;
                    let known = watch.key(&file).and_then(|k| watch.version(&k));
                    if let (Some(of), Some(now)) = (c["textDocument"]["version"].as_i64(), known)
                        && of != now
                    {
                        return Err(format!("the server's edit is of another version of {}", file.display()));
                    }
                    out.files.push((file, pieces(&c["edits"])?));
                }
            }
        }
    } else if let Some(all) = edit["changes"].as_object() {
        for (uri, edits) in all {
            out.files.push((path(&json!(uri))?, pieces(edits)?));
        }
    }
    for (file, _) in &out.files {
        if let Some((_, shown)) = watch.key(file).and_then(|k| watch.open_in_window(&k)) {
            let disk = read(file).await.map(|t| t.replace("\r\n", "\n"));
            if shown.map(|t| t.replace("\r\n", "\n")) != disk {
                return Err(format!(
                    "the window has changes in {} that are not saved: they are saved first",
                    file.display()
                ));
            }
        }
    }
    Ok(out)
}

/// The most fixes of a line that are looked at.
const MOST_FIXES: usize = 20;

#[async_trait::async_trait]
impl Changer for Nav {
    async fn rename(&self, file: &Path, symbol: &str, near: Option<usize>, to: &str) -> Result<Said<Edits>, No> {
        let at = self.at(file).map_err(No::Server)?;
        // A rename looks at the whole project: longer than a question.
        let until = Instant::now() + self.wait * 3;
        let ready = at.as_on_disk(file, until).await?;
        let Some(spot) = code_nav::locate(&ready.text, symbol, near) else {
            return Err(No::Change(format!("{symbol} is not in the file")));
        };
        at.at_rest(Instant::now() + self.wait).await;
        if at.watch.busy.now().is_some() {
            return Ok(at.said(Edits::default(), Some(spot.line), None));
        }
        let uri = at.watch.server_uri(&at.key);
        let position = json!({"line": spot.line - 1, "character": spot.units});
        let params = json!({"textDocument": {"uri": uri}, "position": position, "newName": to});
        let result = at.change("textDocument/rename", &params, until, self.wait * 3).await?;
        if result.is_null() {
            return Err(No::Change(format!("{} cannot rename what stands at line {}", at.name, spot.line)));
        }
        let mut edits = edits_of(&result, &at.watch).await.map_err(No::Change)?;
        if at.looks_again(edits.files.iter().map(|(f, _)| f), until).await {
            let result = at.change("textDocument/rename", &params, until, self.wait * 3).await?;
            edits = edits_of(&result, &at.watch).await.map_err(No::Change)?;
        }
        Ok(at.said(edits, Some(spot.line), None))
    }

    async fn rename_file(&self, from: &Path, to: &Path) -> Result<Said<Edits>, No> {
        let at = self.at(from).map_err(No::Server)?;
        let until = Instant::now() + self.wait * 3;
        let Some(new) = at.watch.key(to) else {
            return Err(No::Change("the new place is outside the folder the language servers run in".into()));
        };
        at.as_on_disk(from, until).await?;
        at.at_rest(Instant::now() + self.wait).await;
        if at.watch.busy.now().is_some() {
            return Ok(at.said(Edits::default(), None, None));
        }
        let (old, new) = (at.watch.server_uri(&at.key), at.watch.server_uri(&new));
        let params = json!({"files": [{"oldUri": old, "newUri": new}]});
        let result = at.change("workspace/willRenameFiles", &params, until, self.wait * 3).await?;
        let mut edits = edits_of(&result, &at.watch).await.map_err(No::Change)?;
        if at.looks_again(edits.files.iter().map(|(f, _)| f), until).await {
            let result = at.change("workspace/willRenameFiles", &params, until, self.wait * 3).await?;
            edits = edits_of(&result, &at.watch).await.map_err(No::Change)?;
        }
        Ok(at.said(edits, None, None))
    }

    async fn fixes(&self, file: &Path, line: usize) -> Result<Said<Vec<Fix>>, No> {
        let at = self.at(file).map_err(No::Server)?;
        let until = Instant::now() + self.wait * 3;
        let mut fixes = self.fixes_of(&at, file, line, until).await?;
        let files: Vec<PathBuf> =
            fixes.iter().flat_map(|f| f.edits.iter()).flat_map(|e| e.files.iter().map(|(f, _)| f.clone())).collect();
        if at.looks_again(files.iter(), until).await {
            fixes = self.fixes_of(&at, file, line, until).await?;
        }
        Ok(at.said(fixes, Some(line), None))
    }

    fn wrote(&self, files: &[(PathBuf, Wrote)]) {
        let of = |w: Wrote| match w {
            Wrote::Made => 1,
            Wrote::Changed => 2,
            Wrote::Gone => 3,
        };
        let changes: Vec<(PathBuf, u8)> = files.iter().map(|(f, w)| (f.clone(), of(*w))).collect();
        for watch in self.servers.watches().into_iter().filter(|w| w.ready()) {
            for (f, w) in files {
                let Some(key) = watch.key(f) else { continue };
                match w {
                    Wrote::Gone => watch.forget(&key),
                    // One the driver has open there is known by the text it was told, not the disk's: without the new
                    // one, the next look at another file would find errors that are not there.
                    _ if watch.owned().iter().any(|(k, ..)| *k == key) => {
                        let stamp = std::fs::metadata(f).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
                        if let Some(text) = std::fs::read(f).ok().and_then(super::relay::text_from) {
                            watch.tell(&key, &language(f), &text, stamp);
                        }
                    }
                    _ => {}
                }
            }
            watch.files_changed(&changes);
        }
    }
}

impl Nav {
    /// The fixes a server offers for a line of a file.
    async fn fixes_of(&self, at: &At, file: &Path, line: usize, until: Instant) -> Result<Vec<Fix>, No> {
        let ready = at.as_on_disk(file, until).await?;
        let items = newest(&at.watch, &at.key, &ready.told, Instant::now() + self.wait).await;
        let n = line as u64 - 1;
        let on = |d: &Value| {
            let of = |k: &str| d["range"][k]["line"].as_u64().unwrap_or(u64::MAX);
            of("start") <= n && n <= of("end")
        };
        let here: Vec<Value> = items.unwrap_or_default().into_iter().filter(on).collect();
        let units = ready.text.lines().nth(line - 1).map_or(0, |l| l.encode_utf16().count());
        let range = match &here[..] {
            [one] => one["range"].clone(),
            _ => json!({"start": {"line": n, "character": 0}, "end": {"line": n, "character": units}}),
        };
        let params = json!({
            "textDocument": {"uri": at.watch.server_uri(&at.key)},
            "range": range,
            "context": {"diagnostics": here, "only": ["quickfix"], "triggerKind": 1}
        });
        let result = at.change("textDocument/codeAction", &params, until, self.wait * 3).await?;
        let mut out = Vec::new();
        for a in result.as_array().into_iter().flatten().take(MOST_FIXES) {
            let kind = a["kind"].as_str().unwrap_or("quickfix");
            let Some(title) = a["title"].as_str().filter(|_| kind.starts_with("quickfix") && a["disabled"].is_null())
            else {
                continue;
            };
            let mut edit = a["edit"].clone();
            if edit.is_null()
                && !a["data"].is_null()
                && let Ok(whole) = at.change("codeAction/resolve", a, until, self.wait * 3).await
            {
                edit = whole["edit"].clone();
            }
            if edit.is_null() {
                // A command that is only an edit in another form (typescript-language-server's own).
                let command = if a["command"].is_object() { &a["command"] } else { a };
                let first = &command["arguments"][0];
                if first["changes"].is_object() || first["documentChanges"].is_array() {
                    edit = first.clone();
                }
            }
            let edits = match edit.is_null() {
                true => Err("it is a command of the server's, which is not run here".to_string()),
                false => edits_of(&edit, &at.watch).await,
            };
            out.push(Fix { title: title.to_string(), preferred: a["isPreferred"] == true, edits });
        }
        Ok(out)
    }
}

impl Nav {
    /// What every server has published for the folder's files: only those it has looked at. The driver's own that
    /// changed on disk since are told first, and waited for: what was wrong in them may be put right.
    async fn all_problems(&self) -> Result<Said<Vec<Problem>>, String> {
        let (mut names, mut busy, mut got) = (Vec::new(), Vec::new(), Vec::new());
        let until = Instant::now() + self.wait;
        let mut old = false;
        for (name, watch) in self.servers.watches_named() {
            if !watch.ready() {
                continue;
            }
            let anew = tokio::time::timeout_at(until, refresh(&watch, None)).await;
            old |= anew.is_err();
            for (key, told) in anew.unwrap_or_default() {
                old |= newest(&watch, &key, &told, until).await.is_none();
            }
            busy.extend(watch.busy.now());
            for (path, items) in watch.all_published() {
                got.extend(problems(&path, &items));
            }
            names.push(name);
        }
        if names.is_empty() {
            return Err("no language server runs".into());
        }
        let mut note =
            "These are of the files the servers have looked at: a check or a build finds the rest.".to_string();
        if old {
            note.push_str(" Files changed just now may not be looked at yet.");
        }
        Ok(Said {
            server: names.join(", "),
            busy: (!busy.is_empty()).then(|| busy.join(", ")),
            line: None,
            note: Some(note),
            got,
        })
    }
}

/// A line or a column of the protocol's, counted from 1. A server may say any number.
fn from_one(n: &Value) -> usize {
    (n.as_u64().unwrap_or(0) as usize).saturating_add(1)
}

/// The places of a definition's or references' answer: a Location, a list of them, or a list of LocationLinks.
fn places(result: &Value, watch: &Watch) -> Vec<Place> {
    let one = |v: &Value| {
        let (uri, range) = match v["targetUri"].as_str() {
            Some(uri) => (
                uri,
                if v["targetSelectionRange"].is_object() { &v["targetSelectionRange"] } else { &v["targetRange"] },
            ),
            None => (v["uri"].as_str()?, &v["range"]),
        };
        // A page the server made up (a decompiled class) is named by its address: nothing of it can be read.
        let file = watch.path(uri).unwrap_or_else(|| PathBuf::from(uri));
        let at = |k: &str| from_one(&range["start"][k]);
        Some(Place { file, line: at("line"), col: at("character") })
    };
    match result {
        Value::Array(all) => all.iter().filter_map(one).collect(),
        v => one(v).into_iter().collect(),
    }
}

/// A hover's contents as text: MarkupContent, a MarkedString (words, or code with its language), or a list of those.
fn words(contents: &Value) -> String {
    match contents {
        Value::String(s) => s.trim().to_string(),
        Value::Array(all) => {
            let parts: Vec<String> = all.iter().map(words).filter(|w| !w.is_empty()).collect();
            parts.join("\n\n")
        }
        v => {
            let text = v["value"].as_str().unwrap_or("").trim();
            match v["language"].as_str() {
                Some(l) if !text.is_empty() => format!("```{l}\n{text}\n```"),
                _ => text.to_string(),
            }
        }
    }
}

/// The errors and warnings among a server's diagnostics.
pub fn problems(file: &Path, items: &[Value]) -> Vec<Problem> {
    let one = |d: &Value| {
        let severity = match d["severity"].as_i64() {
            // The protocol leaves one without a severity to the client: taken as an error.
            Some(1) | None => Severity::Error,
            Some(2) => Severity::Warning,
            _ => return None,
        };
        let at = |k: &str| from_one(&d["range"]["start"][k]);
        Some(Problem {
            file: file.to_path_buf(),
            line: at("line"),
            col: at("character"),
            severity,
            message: d["message"].as_str().unwrap_or("").to_string(),
        })
    };
    items.iter().filter_map(one).collect()
}

// Not yet run on Windows: the paths of a fake server's are Unix ones (as in `ide_lsp::tests`).
#[cfg(all(test, unix))]
mod tests;
