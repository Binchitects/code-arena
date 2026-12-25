//! The PET's characters. A pack is a folder, or the same as one zip file, with a `pet.json` and the pictures it names;
//! it is read and drawn in a process of this program's own ([`CHILD`]), and every face shows only the strips of
//! frames written there. Nothing of a pack runs, none of its words go to the model, and none comes from a project.
//!
//! - [`find`] lists the packs there are, [`strip`] gives one state's frames, kept once drawn;
//! - [`look`] is the page shown before a stranger's pack is brought in, [`install`] brings in what was shown, by its
//!   hash, and [`remove`] takes it away again. One a person put in a folder of theirs has its page shown too before it
//!   can be drawn ([`Found::new`]): `known.json` in the folder of the ones brought in says which were;
//! - [`check`] says every fault of a pack, [`example`] writes the beginnings of one;
//! - [`state`] is what a character shows, worked out from the driver's messages.
//!
//! docs/pets.md is the format in words.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod builtin;
mod child;
#[cfg(feature = "draw")]
mod draw;
pub mod names;
mod pack;
pub mod state;
mod svg;

pub use child::TIMEOUT;
use pack::{MANIFEST, Pack, fault, hex};

/// The pack format this version reads; a higher one is refused.
pub const FORMAT: u32 = 1;
/// The first argument this program is run with to check or draw a pack.
pub const CHILD: &str = "__bake-pet";

/// The folders packs are looked for in, after the ones built in. The first pack with an id has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders {
    /// The person's own: `<config>/pets`, then `~/.code-arena/pets`.
    pub yours: Vec<PathBuf>,
    /// The ones brought in: `<data>/pets`.
    pub installed: PathBuf,
    /// The strips drawn and kept: `<data>/pets-made`.
    pub made: PathBuf,
}

/// Where a pack is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    BuiltIn,
    Yours,
    Installed,
}

/// A pack found, with what the picker shows of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub from: From,
    /// Its folder; none for one built in.
    pub at: Option<PathBuf>,
    /// An item of the `pets` message (docs/editor-protocol.md), its `error` said where it cannot be used.
    pub item: serde_json::Value,
    /// Its page was not shown yet ([`look`], [`install`]): it is not drawn before.
    pub new: bool,
}

impl From {
    /// Its name in messages.
    pub fn name(self) -> &'static str {
        match self {
            From::BuiltIn => "built-in",
            From::Yours => "yours",
            From::Installed => "installed",
        }
    }
}

/// Why a pack is refused: the file, and the words for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub file: String,
    pub why: String,
}

/// What a strip is asked for: a state of a pack at a size, in the person's colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub id: String,
    pub state: state::State,
    /// A frame's height in the screen's own pixels.
    pub px: u32,
    /// The pack's part of `pet.colors` (`{"look": "night", "skin": "#…"}`), or null.
    pub colors: serde_json::Value,
    /// A line of this colour (`#rrggbb`) around the character, for a theme of high contrast.
    pub outline: Option<String>,
}

/// How a strip is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Play {
    Loop,
    /// Once, then its last frame stays.
    Once,
    /// Played, then some seconds of rest.
    Rest,
}

impl Play {
    /// Its name in packs and messages.
    pub fn name(self) -> &'static str {
        match self {
            Play::Loop => "loop",
            Play::Once => "once",
            Play::Rest => "rest",
        }
    }

    pub fn parse(name: &str) -> Option<Play> {
        [Play::Loop, Play::Once, Play::Rest].into_iter().find(|p| p.name() == name)
    }
}

/// One state's frames side by side in one PNG written by us.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    /// The state it shows: the one asked for, or what it falls back to.
    pub shown: state::State,
    pub png: Vec<u8>,
    /// The PNG's SHA-256, in hexadecimal.
    pub hash: String,
    /// A frame's width and height.
    pub cell: (u32, u32),
    /// How long each frame stays, in milliseconds: as many as there are frames.
    pub ms: Vec<u32>,
    pub play: Play,
    /// The frame shown where nothing is to move.
    pub still: usize,
}

/// The page shown before a pack is brought in.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The hash of all it holds: what [`install`] is told.
    pub sha256: String,
    /// What it says of itself (docs/editor-protocol.md, `pet_shown`).
    pub report: Value,
    /// Its idle frames side by side; none where nothing draws.
    pub preview: Option<Preview>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub png: Vec<u8>,
    pub cell: (u32, u32),
    /// The frame it stands still in.
    pub still: usize,
}

/// What a build without a drawer says.
pub const NO_DRAWER: &str = "This build of Code Arena has no window and draws no characters.";
/// How many packs of one folder are looked at.
const MOST_PACKS: usize = 200;
/// How much the kept strips may be together.
const MOST_KEPT: u64 = 64 * 1024 * 1024;
/// One more whenever a strip of the same pack would look otherwise.
const BAKER: u32 = 1;

/// A frame's height as one is drawn.
fn height(px: u32) -> u32 {
    px.clamp(16, 512)
}

/// The packs of the folders of one kind, in the order they are looked for: the folder, or why it is not one.
fn folders_of(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // A link of the person's own to where they draw it is followed; one in a pack is not.
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')))
        .take(MOST_PACKS)
        .collect();
    all.sort();
    all
}

/// The folders packs are in, after the ones built in, each with where that is.
fn places(folders: &Folders) -> Vec<(From, PathBuf)> {
    let yours = folders.yours.iter().flat_map(|d| folders_of(d)).map(|p| (From::Yours, p));
    // Nowhere to bring any in: none.
    let installed = Some(&folders.installed).filter(|d| !d.as_os_str().is_empty());
    yours.chain(installed.into_iter().flat_map(|d| folders_of(d)).map(|p| (From::Installed, p))).collect()
}

/// Every pack there is, the ones built in first.
pub fn find(folders: &Folders) -> Vec<Found> {
    let mut out: Vec<Found> = builtin::ids()
        .filter_map(|id| {
            let pack = pack::whole(&builtin::files(id)?, true).ok()?;
            let mut item = pack.item();
            item["from"] = json!(From::BuiltIn.name());
            Some(Found { id: id.into(), from: From::BuiltIn, at: None, item, new: false })
        })
        .collect();
    let known = Known::read(folders);
    for (from, at) in places(folders) {
        let looked = pack::glance(&at).and_then(|(files, _)| pack::outside(&files));
        let other = |id: &str| out.iter().find(|f| f.id == id && f.item["error"].is_null());
        let (id, item, new) = match looked {
            Ok(pack) => {
                let mut item = pack.item();
                match other(&pack.id) {
                    Some(o) if o.from == From::BuiltIn => {
                        item["error"] = json!(format!("The id {} is a built-in character's.", pack.id));
                    }
                    Some(o) => {
                        let first = o.at.as_deref().unwrap_or(Path::new("")).display();
                        item["error"] = json!(format!("The id {} is that of the one in {first}.", pack.id));
                    }
                    None => {}
                }
                let new = !known.has(&pack.id, from, &at);
                (pack.id, item, new)
            }
            Err(faults) => {
                let name = names::line(&at.file_name().unwrap_or_default().to_string_lossy(), 64);
                let why = faults.first().map(said).unwrap_or_default();
                (name.clone(), json!({"id": name, "name": name, "error": why}), true)
            }
        };
        let mut found = Found { id, from, at: Some(at), item, new };
        found.item["from"] = json!(from.name());
        found.item["at"] = json!(found.at.as_deref().map(|p| p.display().to_string()));
        if new && found.item["error"].is_null() {
            found.item["new"] = json!(true);
        }
        out.push(found);
    }
    out
}

/// A fault in one line.
pub fn said(f: &Fault) -> String {
    if f.file.is_empty() { f.why.clone() } else { format!("{}: {}", f.file, f.why) }
}

/// A pack's files are those of a character built in.
fn is_ours(files: &pack::Files) -> bool {
    let id = files.get(MANIFEST).and_then(|b| serde_json::from_slice::<Value>(b).ok());
    let id = id.as_ref().and_then(|v| v["id"].as_str());
    id.and_then(builtin::files).is_some_and(|own| pack::hash(&own) == pack::hash(files))
}

/// Files held against every rule: the page of the pack they are.
fn checked(files: &pack::Files) -> Result<Value, Vec<Fault>> {
    let ours = is_ours(files);
    let mut pack = pack::whole(files, ours)?;
    if !ours && builtin::ids().any(|id| id == pack.id) {
        return Err(vec![fault(MANIFEST, format!("id: {} is a built-in character's.", pack.id))]);
    }
    #[cfg(feature = "draw")]
    {
        let faults = draw::try_all(&pack, files);
        if !faults.is_empty() {
            return Err(faults);
        }
    }
    pack.unused.extend(pack.pale(files));
    let mut report = pack.report(files);
    // Called format 1 once the card and the IDE's PET have shown packs of each kind of art.
    report["draft"] = json!(true);
    report["drawn"] = json!(cfg!(feature = "draw"));
    Ok(report)
}

/// A folder or a `.capet` file read as a pack: the page shown before it is brought in, or every fault of it. It reads a
/// stranger's files in this process: a program that must go on asks [`look`].
pub fn check(path: &Path) -> Result<Value, Vec<Fault>> {
    checked(&pack::read(path)?)
}

fn text(path: &Path) -> Result<&str, Vec<Fault>> {
    path.to_str().ok_or_else(|| vec![fault(path.display().to_string(), "Its path cannot be written as text.")])
}

fn work(folders: &Folders) -> PathBuf {
    folders.made.join("work")
}

/// [`check`] done by `program` (this program) run again, with a picture of the character.
pub fn look(folders: &Folders, program: &Path, path: &Path) -> Result<Page, Vec<Fault>> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let asked = json!({"do": "look", "path": text(&path)?});
    let (said, dir) = child::ask(program, &work(folders), &asked, TIMEOUT)?;
    let pair = |v: &Value| Some((v[0].as_u64()? as u32, v[1].as_u64()? as u32));
    let preview = pair(&said["size"]).zip(pair(&said["cell"])).and_then(|(size, cell)| {
        Some(Preview { png: child::picture(&dir, size)?, cell, still: said["still"].as_u64()? as usize })
    });
    let report = said["report"].clone();
    Ok(Page { sha256: report["sha256"].as_str().unwrap_or_default().into(), report, preview })
}

/// Brings in the pack at `path`, when it still is the one whose page was shown (its hash): its id. One that lies in a
/// folder of the person's own stays there, and may be chosen from now on.
pub fn install(folders: &Folders, program: &Path, path: &Path, sha256: &str) -> Result<String, Vec<Fault>> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let asked = json!({"do": "install", "path": text(&path)?, "sha256": sha256});
    let (said, dir) = child::ask(program, &work(folders), &asked, TIMEOUT)?;
    let id = said["id"].as_str().filter(|id| names::is_id(id)).unwrap_or_default().to_string();
    let cannot = |e: std::io::Error| vec![fault(&id, format!("It could not be brought in: {e}."))];
    if id.is_empty() {
        return Err(vec![fault(text(&path)?, "It could not be brought in.")]);
    }
    if builtin::ids().any(|b| b == id) {
        return Err(vec![fault(&id, "The id is a built-in character's.")]);
    }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    let mine = find(folders).into_iter().find(|f| f.id == id && f.from == From::Yours && f.item["error"].is_null());
    let entry = |from: From, at: &Path| json!({"id": id, "from": from.name(), "at": at.display().to_string(), "version": said["version"], "sha256": sha256});
    if let Some(at) = mine.and_then(|f| f.at) {
        if real(&at) != real(&path) {
            let why = format!("You have one of that id already, in {}.", at.display());
            return Err(vec![fault(&id, why)]);
        }
        Known::learn(folders, entry(From::Yours, &at)).map_err(cannot)?;
        return Ok(id);
    }
    let to = folders.installed.join(&id);
    std::fs::create_dir_all(&folders.installed).map_err(cannot)?;
    // The one there, another version of it, goes once this one is in its place.
    if std::fs::symlink_metadata(&to).is_ok() {
        std::fs::rename(&to, dir.0.join("before")).map_err(cannot)?;
    }
    if let Err(e) = std::fs::rename(dir.0.join("pack"), &to) {
        let _ = std::fs::rename(dir.0.join("before"), &to);
        return Err(cannot(e));
    }
    Known::learn(folders, entry(From::Installed, &to)).map_err(cannot)?;
    Ok(id)
}

/// Takes away a pack that was brought in. One built in stays, and one in a folder of the person's own is theirs to
/// delete.
pub fn remove(folders: &Folders, id: &str) -> Result<(), Fault> {
    let all = find(folders);
    let of = |from: From| all.iter().find(|f| f.id == id && f.from == from);
    if let Some(at) = of(From::Installed).and_then(|f| f.at.as_deref()) {
        std::fs::remove_dir_all(at).map_err(|e| fault(id, format!("It could not be taken away: {e}.")))?;
        return Known::forget(folders, id).map_err(|e| fault(id, format!("It could not be taken off the list: {e}.")));
    }
    Err(match (of(From::BuiltIn), of(From::Yours).and_then(|f| f.at.as_deref())) {
        (Some(_), _) => fault(id, "It is built in."),
        (_, Some(at)) => fault(id, format!("It is a folder of your own: delete {} yourself.", at.display())),
        _ => fault(id, "There is no such character."),
    })
}

/// Which packs had their page shown: `known.json` beside the ones brought in.
struct Known(Vec<Value>);

impl Known {
    fn file(folders: &Folders) -> PathBuf {
        folders.installed.join("known.json")
    }

    fn read(folders: &Folders) -> Known {
        let v = std::fs::read(Known::file(folders)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        Known(v.and_then(|v| v["packs"].as_array().cloned()).unwrap_or_default())
    }

    /// One brought in is known by its id alone (its folder may be put back on another computer), one of the person's own
    /// by its place too.
    fn has(&self, id: &str, from: From, at: &Path) -> bool {
        self.0.iter().any(|p| {
            p["id"] == id
                && p["from"] == from.name()
                && (from == From::Installed || p["at"].as_str() == Some(&at.display().to_string()))
        })
    }

    fn learn(folders: &Folders, entry: Value) -> std::io::Result<()> {
        Known::write(folders, |all| {
            all.retain(|p| p["id"] != entry["id"]);
            all.push(entry);
        })
    }

    fn forget(folders: &Folders, id: &str) -> std::io::Result<()> {
        Known::write(folders, |all| all.retain(|p| p["id"] != id))
    }

    fn write(folders: &Folders, change: impl FnOnce(&mut Vec<Value>)) -> std::io::Result<()> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = Known::read(folders).0;
        change(&mut all);
        std::fs::create_dir_all(&folders.installed)?;
        let text = serde_json::to_string_pretty(&json!({"format": 1, "packs": all}))?;
        replace(&Known::file(folders), text.as_bytes())
    }
}

/// A file written whole or not at all.
fn replace(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{n}.tmp", std::process::id()));
    let temp = to.with_file_name(name);
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, to).inspect_err(|_| drop(std::fs::remove_file(&temp)))
}

/// Where the pack of an id is, and what is known of it without its art.
struct Located {
    /// None: built in.
    at: Option<PathBuf>,
    pack: Pack,
    /// Another once any of its files is.
    stamp: String,
}

fn locate(folders: &Folders, id: &str) -> Result<Located, Fault> {
    if let Some(files) = builtin::files(id) {
        let pack = pack::whole(&files, true).map_err(|f| first(f, id))?;
        return Ok(Located { at: None, pack, stamp: pack::hash(&files) });
    }
    let known = Known::read(folders);
    let mut why = fault(id, "There is no such character.");
    for (from, at) in places(folders) {
        let looked = pack::glance(&at).and_then(|(files, stamp)| Ok((pack::outside(&files)?, stamp)));
        match looked {
            Ok((pack, stamp)) if pack.id == id => {
                if !known.has(id, from, &at) {
                    return Err(fault(id, "It is new here: look at what it holds first (Import a Pet…)."));
                }
                return Ok(Located { at: Some(at), pack, stamp });
            }
            // Its folder has the id's name, so this is likely why it is not found.
            Err(faults) if at.file_name().is_some_and(|n| n == id) => why = first(faults, id),
            _ => {}
        }
    }
    Err(why)
}

fn first(faults: Vec<Fault>, id: &str) -> Fault {
    faults.into_iter().next().unwrap_or_else(|| fault(id, "It cannot be read."))
}

/// The strips being drawn: two at once, and none by two at a time.
static DRAWING: (Mutex<Vec<String>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());

/// A strip's turn to be drawn; it ends when dropped.
struct Turn(String);

impl Turn {
    fn take(key: &str) -> Turn {
        let mut now = DRAWING.0.lock().unwrap_or_else(|e| e.into_inner());
        while now.len() >= 2 || now.iter().any(|k| k == key) {
            now = DRAWING.1.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        now.push(key.into());
        Turn(key.into())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        DRAWING.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != self.0);
        DRAWING.1.notify_all();
    }
}

/// The strip asked for, from the ones kept or drawn now by `program` (this program) run again.
pub fn strip(folders: &Folders, program: &Path, asked: &Asked) -> Result<Strip, Fault> {
    strip_within(folders, program, asked, TIMEOUT)
}

/// As [`strip`], with another time for the drawing.
pub fn strip_within(folders: &Folders, program: &Path, asked: &Asked, limit: Duration) -> Result<Strip, Fault> {
    let Located { at, pack, stamp } = locate(folders, &asked.id)?;
    let shown = pack.shows(asked.state);
    let px = height(asked.px);
    // Only what changes the picture is in the key: a colour the pack does not know is not.
    let new: BTreeMap<String, String> = pack.colors(&asked.colors);
    let outline = asked.outline.as_deref().and_then(names::color);
    let key = json!([BAKER, stamp, shown.name(), px, new, outline]).to_string();
    let key = hex(&Sha256::digest(key.as_bytes()));
    if let Some(kept) = Kept::read(folders, &key) {
        return Ok(kept);
    }
    let _turn = Turn::take(&key);
    // Another face may have asked for it meanwhile.
    if let Some(kept) = Kept::read(folders, &key) {
        return Ok(kept);
    }
    let mut ask = json!({"do": "strip", "id": asked.id, "state": shown.name(), "px": px, "colors": asked.colors,
        "outline": outline});
    match &at {
        Some(at) => ask["path"] = json!(text(at).map_err(|f| first(f, &asked.id))?),
        None => ask["builtin"] = json!(asked.id),
    }
    let (said, dir) = child::ask(program, &work(folders), &ask, limit).map_err(|f| first(f, &asked.id))?;
    let bad = || fault(&asked.id, "It could not be drawn.");
    let mut strip = Kept::strip(&said, Vec::new()).ok_or_else(bad)?;
    let size = (strip.cell.0.saturating_mul(strip.ms.len() as u32), strip.cell.1);
    strip.png = child::picture(&dir, size).filter(|p| hex(&Sha256::digest(p)) == strip.hash).ok_or_else(bad)?;
    // Not kept (a full disk): drawn again the next time.
    let _ = Kept::write(folders, &key, &said, &strip.png);
    Ok(strip)
}

/// The strips drawn before: `KEY.png`, and `KEY.json` that says what is in it.
struct Kept;

impl Kept {
    fn strip(said: &Value, png: Vec<u8>) -> Option<Strip> {
        let ms: Vec<u32> =
            said["ms"].as_array()?.iter().map(|n| n.as_u64().map(|n| n as u32)).collect::<Option<_>>()?;
        let still = said["still"].as_u64()? as usize;
        let cell = (said["cell"][0].as_u64()? as u32, said["cell"][1].as_u64()? as u32);
        (!ms.is_empty() && ms.len() <= pack::MOST_FRAMES && still < ms.len()).then_some(())?;
        Some(Strip {
            shown: state::State::parse(said["shown"].as_str()?)?,
            png,
            hash: said["hash"].as_str()?.into(),
            cell,
            ms,
            play: Play::parse(said["play"].as_str()?)?,
            still,
        })
    }

    fn read(folders: &Folders, key: &str) -> Option<Strip> {
        let picture = folders.made.join(format!("{key}.png"));
        let said: Value =
            serde_json::from_slice(&std::fs::read(folders.made.join(format!("{key}.json"))).ok()?).ok()?;
        let strip = Kept::strip(&said, std::fs::read(&picture).ok()?)?;
        (hex(&Sha256::digest(&strip.png)) == strip.hash).then_some(())?;
        // The ones not used for longest go first: this one was used now.
        if let Ok(f) = std::fs::File::options().append(true).open(&picture) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        Some(strip)
    }

    fn write(folders: &Folders, key: &str, said: &Value, png: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&folders.made)?;
        replace(&folders.made.join(format!("{key}.png")), png)?;
        replace(&folders.made.join(format!("{key}.json")), said.to_string().as_bytes())?;
        Kept::trim(&folders.made, MOST_KEPT);
        Ok(())
    }

    /// The strips not used for longest taken away until the others are `most` together.
    fn trim(made: &Path, most: u64) {
        let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(made)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
            .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path()))))
            .collect();
        all.sort();
        let mut sum: u64 = all.iter().map(|(_, n, _)| n).sum();
        for (_, n, p) in all {
            if sum <= most {
                break;
            }
            sum -= n;
            let _ = std::fs::remove_file(p.with_extension("json"));
            let _ = std::fs::remove_file(p);
        }
    }
}

/// This program run again as [`CHILD`]: its exit code.
pub fn child(args: &[OsString]) -> i32 {
    child::run(args)
}

/// Writes the beginnings of a character into `folder` (made; an empty one is taken too): its id, which is the folder's
/// name where that can be one.
pub fn example(folder: &Path) -> Result<String, String> {
    if std::fs::read_dir(folder).is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("{} is not empty.", folder.display()));
    }
    let full = std::path::absolute(folder).unwrap_or_else(|_| folder.into());
    let name = full.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let free = names::is_id(&name) && name != pack::OURS && name != "none" && builtin::ids().all(|b| b != name);
    let id = if free { name } else { "my-pet".to_string() };
    for (path, content) in builtin::EXAMPLE {
        let to = path.split('/').fold(folder.to_path_buf(), |p, part| p.join(part));
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let content = content.replace("\"my-pet\"", &format!("\"{id}\""));
        std::fs::write(&to, content).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(id)
}

#[cfg(test)]
mod tests;
