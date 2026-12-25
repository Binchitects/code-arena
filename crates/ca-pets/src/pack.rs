//! A pack read: a folder, or the same as one zip file, into memory under limits, and its `pet.json` made sense of.
//! docs/pets.md is the format in words, for the people who draw packs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::state::State;
use crate::{FORMAT, Fault, names};

/// The limits of a pack: a zip, all its files, how many, its `pet.json`, one SVG and one picture.
pub const MOST_ZIP: u64 = 12 * 1024 * 1024;
pub const MOST_BYTES: u64 = 24 * 1024 * 1024;
pub const MOST_FILES: usize = 256;
pub const MOST_JSON: u64 = 64 * 1024;
pub const MOST_SVG: u64 = 256 * 1024;
pub const MOST_PICTURE: u64 = 8 * 1024 * 1024;
/// A picture's most pixels across and down.
pub const MOST_WIDE: u32 = 2048;
pub const MOST_HIGH: u32 = 2304;
/// The canvas: what each frame is drawn on.
pub const CANVAS: std::ops::RangeInclusive<u64> = 32..=512;
/// Frames in a state, and in all of them.
pub const MOST_FRAMES: usize = 64;
pub const MOST_IN_ALL: usize = 160;
/// How long a frame stays, in milliseconds.
pub const FRAME_MS: std::ops::RangeInclusive<u64> = 100..=60_000;
const MOST_PALETTE: usize = 8;
const MOST_LOOKS: usize = 16;

pub const MANIFEST: &str = "pet.json";
/// Who draws the characters that are built in: a publisher nobody else can be.
pub const OURS: &str = "codearena";
/// Ids that mean something else in the settings.
const NOT_IDS: &[&str] = &["none", OURS];
/// Known names nothing reads yet: the files they name belong to the pack.
const RESERVED: &[&str] = &["picture", "slots", "accessories", "sounds"];
/// The other keys of `pet.json`.
const KEYS: &[&str] = &[
    "format",
    "id",
    "publisher",
    "version",
    "name",
    "description",
    "author",
    "license",
    "credits",
    "canvas",
    "palette",
    "looks",
    "sheet",
    "states",
];

/// A pack's files, by their paths in it (joined by `/`).
pub type Files = BTreeMap<String, Vec<u8>>;

/// Words of a pack, by language; one with no language has "".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words(Vec<(String, String)>);

impl Words {
    fn read(v: &Value, most: usize) -> Option<Words> {
        let all: Vec<(String, String)> = match v {
            Value::String(s) => vec![(String::new(), names::line(s, most))],
            Value::Object(o) => o
                .iter()
                .take(32)
                .filter_map(|(k, v)| Some((names::line(k, 16), names::line(v.as_str()?, most))))
                .collect(),
            _ => return None,
        };
        let all: Vec<_> = all.into_iter().filter(|(_, w)| !w.is_empty()).collect();
        (!all.is_empty()).then_some(Words(all))
    }

    /// In English, else the first there is.
    pub fn shown(&self) -> &str {
        self.0.iter().find(|(l, _)| l == "en").or(self.0.first()).map_or("", |(_, w)| w)
    }

    /// Every language's, when there are several.
    fn all(&self) -> Option<Value> {
        (self.0.len() > 1).then(|| Value::Object(self.0.iter().map(|(l, w)| (l.clone(), json!(w))).collect()))
    }
}

/// One of the colours of a pack a person may change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paint {
    pub id: String,
    pub name: Words,
    /// As it stands in the art, `#rrggbb`.
    pub color: String,
}

/// Several colours changed at once, by a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub id: String,
    pub name: Words,
    pub colors: BTreeMap<String, String>,
}

/// A picture that holds many frames in a grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    pub file: String,
    pub columns: u32,
    pub rows: u32,
    pub cell: (u32, u32),
}

/// A frame's art.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Art {
    File(String),
    /// A cell of the sheet, counted from 0, row by row.
    Cell(u32),
}

/// How a state is played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frames {
    pub art: Vec<Art>,
    pub ms: Vec<u32>,
    pub play: crate::Play,
    pub still: usize,
}

/// What a `pet.json` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub id: String,
    pub publisher: String,
    pub version: String,
    pub name: Words,
    pub description: Option<Words>,
    pub author: String,
    pub author_url: String,
    pub license: String,
    pub credits: String,
    pub canvas: (u32, u32),
    pub palette: Vec<Paint>,
    pub looks: Vec<Look>,
    pub sheet: Option<Sheet>,
    pub states: BTreeMap<State, Frames>,
    /// Keys and states this version does nothing with.
    pub unused: Vec<String>,
    /// The files the reserved keys name.
    reserved: BTreeSet<String>,
}

impl Pack {
    /// The state shown for another: itself, or the first it falls back to that the pack has.
    pub fn shows(&self, state: State) -> State {
        let mut at = state;
        while !self.states.contains_key(&at) {
            match at.fallback() {
                Some(s) => at = s,
                None => break,
            }
        }
        at
    }

    /// The colours a person chose (`{"look": "night", "skin": "#…"}`) as what takes the place of what: the look's, and
    /// the single ones over it. What the pack does not know is passed over.
    pub fn colors(&self, chosen: &Value) -> BTreeMap<String, String> {
        let look = chosen["look"].as_str().and_then(|id| self.looks.iter().find(|l| l.id == id));
        self.palette
            .iter()
            .filter_map(|p| {
                let own = chosen[&p.id].as_str().and_then(names::color);
                let new = own.or_else(|| look.and_then(|l| l.colors.get(&p.id).cloned()))?;
                (new != p.color).then(|| (p.color.clone(), new))
            })
            .collect()
    }

    /// What the picker shows of it: an item of the `pets` message, without `from`.
    pub fn item(&self) -> Value {
        let words = |w: &Words| (w.shown().to_string(), w.all());
        let (name, names) = words(&self.name);
        let mut v = json!({
            "id": self.id, "name": name, "version": self.version, "author": self.author, "license": self.license,
            "states": self.states.keys().map(|s| s.name()).collect::<Vec<_>>(),
            "palette": self.palette.iter()
                .map(|p| json!({"id": p.id, "name": p.name.shown(), "color": p.color})).collect::<Vec<_>>(),
            "looks": self.looks.iter()
                .map(|l| json!({"id": l.id, "name": l.name.shown(), "colors": l.colors})).collect::<Vec<_>>(),
        });
        if let Some(all) = names {
            v["names"] = all;
        }
        if let Some(d) = &self.description {
            v["description"] = json!(d.shown());
        }
        v
    }

    /// The page shown before a pack is brought in: all the picker shows, and what else a person may want to know.
    pub fn report(&self, files: &Files) -> Value {
        let mut v = self.item();
        let falls: Map<String, Value> = State::ALL
            .into_iter()
            .filter(|s| self.shows(*s) != *s)
            .map(|s| (s.name().into(), json!(self.shows(s).name())))
            .collect();
        for (key, value) in [
            ("format", json!(FORMAT)),
            ("publisher", json!(self.publisher)),
            ("url", json!(self.author_url)),
            ("credits", json!(self.credits)),
            ("canvas", json!([self.canvas.0, self.canvas.1])),
            ("falls", Value::Object(falls)),
            ("frames", json!(self.states.values().map(|f| f.art.len()).sum::<usize>())),
            ("files", json!(files.len())),
            ("bytes", json!(files.values().map(Vec::len).sum::<usize>())),
            ("unused", json!(self.unused)),
            ("sha256", json!(hash(files))),
        ] {
            v[key] = value;
        }
        v
    }

    /// The colours of the palette that stand nowhere in the art (`palette.skin`): changing one would change nothing. Only
    /// a pack whose art is all SVG can be asked.
    pub fn pale(&self, files: &Files) -> Vec<String> {
        let mut art = Vec::new();
        for file in self.art() {
            let svg = files.get(file).and_then(|c| std::str::from_utf8(c).ok()).and_then(|t| crate::svg::check(t).ok());
            match svg {
                Some(svg) => art.push(svg),
                None => return Vec::new(),
            }
        }
        let nowhere = |p: &&Paint| !art.iter().any(|s| s.has(&p.color));
        self.palette.iter().filter(nowhere).map(|p| format!("palette.{}", p.id)).collect()
    }

    /// The files the art is in.
    fn art(&self) -> BTreeSet<&str> {
        let frames = self.states.values().flat_map(|f| &f.art).filter_map(|a| match a {
            Art::File(f) => Some(f.as_str()),
            Art::Cell(_) => None,
        });
        frames.chain(self.sheet.as_ref().map(|s| s.file.as_str())).collect()
    }

    /// The files it names.
    fn named(&self) -> BTreeSet<&str> {
        let mut all = self.art();
        all.extend(self.reserved.iter().map(String::as_str));
        all
    }
}

/// The SHA-256 of what a pack holds, in hexadecimal: of each file in the order of their paths' bytes, the path's length
/// and the path, the content's length and the content (each length eight bytes, the largest first). A folder and the zip
/// made of it have the same.
pub fn hash(files: &Files) -> String {
    let mut h = Sha256::new();
    for (path, content) in files {
        for part in [path.as_bytes(), content] {
            h.update((part.len() as u64).to_be_bytes());
            h.update(part);
        }
    }
    hex(&h.finalize())
}

/// Bytes in hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn fault(file: impl Into<String>, why: impl Into<String>) -> Fault {
    Fault { file: file.into(), why: why.into() }
}

fn mb(bytes: u64) -> String {
    if bytes >= 1024 * 1024 { format!("{} MB", bytes / 1024 / 1024) } else { format!("{} KB", bytes / 1024) }
}

/// What a file of this name may be long, and what a longer one is called.
fn most_of(name: &str) -> u64 {
    if name == MANIFEST {
        MOST_JSON
    } else if name.to_ascii_lowercase().ends_with(".svg") {
        MOST_SVG
    } else {
        MOST_PICTURE
    }
}

/// What a desktop leaves in every folder it shows, and in the zips it makes: nobody's, and passed over.
fn litter(path: &str) -> bool {
    path.starts_with("__MACOSX/")
        || matches!(path.rsplit('/').next(), Some(".DS_Store" | "Thumbs.db" | "desktop.ini" | "Desktop.ini"))
}

/// What may lie in a pack with nothing naming it: it is counted, and part of the pack's hash, and otherwise not read.
fn rides_along(path: &str) -> bool {
    if path.starts_with("extra/") {
        return true;
    }
    let low = path.to_ascii_lowercase();
    !path.contains('/')
        && (low.starts_with("readme")
            || low.starts_with("license")
            || low == "preview.png"
            || low == "signature"
            || low.starts_with("signature.")
            || low.ends_with(".sig"))
}

/// The files being gathered, and the faults met.
#[derive(Default)]
struct Gathered {
    files: Files,
    /// Each path in small letters.
    low: BTreeMap<String, String>,
    bytes: u64,
    faults: Vec<Fault>,
    /// Only `pet.json` is read; of the others the names, and how long and how old they are.
    names_only: bool,
    stamp: Sha256,
    /// How many entries of folders were looked at, folders among them.
    looked: usize,
    /// Nothing more is read.
    stop: bool,
}

/// How many faults are said at most.
const MOST_FAULTS: usize = 40;
/// How many entries of a pack's folders are looked at, the folders among them.
const MOST_LOOKED: usize = MOST_FILES * 4;

impl Gathered {
    /// Whether a file of this name is taken: a name that fits, once however its capitals are, and not one too many.
    fn takes(&mut self, path: &str) -> bool {
        let shown = names::line(path, 120);
        if let Err(why) = names::fits(path) {
            self.faults.push(fault(shown, why));
            return false;
        }
        if let Some(other) = self.low.insert(path.to_lowercase(), path.to_string()) {
            self.faults.push(fault(shown, format!("Its name is another file's but for capitals ({other}).")));
            return false;
        }
        true
    }

    /// Its content read, no further than the limits.
    fn put(&mut self, path: String, from: impl Read) {
        let most = most_of(&path).min(MOST_BYTES.saturating_sub(self.bytes));
        let mut content = Vec::new();
        match from.take(most + 1).read_to_end(&mut content) {
            Err(e) => self.faults.push(fault(path, format!("It cannot be read: {e}."))),
            Ok(n) if n as u64 > most_of(&path) => {
                let why = format!("It is larger than {}.", mb(most_of(&path)));
                self.faults.push(fault(path, why));
            }
            Ok(n) => {
                self.bytes += n as u64;
                self.files.insert(path, content);
            }
        }
    }

    /// Whether no more is to be read.
    fn full(&mut self) -> bool {
        if self.low.len() > MOST_FILES {
            self.faults.push(fault("", format!("It holds more than {MOST_FILES} files.")));
            return true;
        }
        if self.bytes > MOST_BYTES {
            self.faults.push(fault("", format!("Its files are more than {}.", mb(MOST_BYTES))));
            return true;
        }
        self.faults.len() >= MOST_FAULTS
    }

    /// Whether enough faults were met: a pack of nothing but faults is not read to its end.
    fn enough(&self) -> bool {
        self.stop || self.faults.len() >= MOST_FAULTS
    }

    fn done(mut self) -> Result<Files, Vec<Fault>> {
        self.faults.truncate(MOST_FAULTS);
        if self.faults.is_empty() { Ok(self.files) } else { Err(self.faults) }
    }
}

/// A pack's folder looked at without reading its art: `pet.json`, the others' names (with no content), and a stamp that
/// is another once a file's length or time is.
pub fn glance(dir: &Path) -> Result<(Files, String), Vec<Fault>> {
    let mut all = Gathered { names_only: true, ..Gathered::default() };
    folder(dir, "", 0, &mut all);
    let stamp = hex(&all.stamp.clone().finalize());
    all.done().map(|files| (files, stamp))
}

/// Every file of a pack, from its folder or its zip.
pub fn read(path: &Path) -> Result<Files, Vec<Fault>> {
    let one = |why: String| vec![fault(path.display().to_string(), why)];
    let meta = std::fs::metadata(path).map_err(|e| one(format!("It cannot be read: {e}.")))?;
    let mut all = Gathered::default();
    if meta.is_dir() {
        folder(path, "", 0, &mut all);
        return all.done();
    }
    if !meta.is_file() {
        return Err(one("It is neither a folder nor a file.".into()));
    }
    if meta.len() > MOST_ZIP {
        return Err(one(format!("It is larger than {}.", mb(MOST_ZIP))));
    }
    let file = std::fs::File::open(path).map_err(|e| one(format!("It cannot be read: {e}.")))?;
    let mut bytes = Vec::new();
    file.take(MOST_ZIP + 1).read_to_end(&mut bytes).map_err(|e| one(format!("It cannot be read: {e}.")))?;
    let not = || one("It is not a pack: a .capet file is a zip.".into());
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| not())?;
    if zip.has_duplicate_names() {
        return Err(one("It holds two files of one name.".into()));
    }
    for i in 0..zip.len() {
        // Every entry may be a fault of its own (a link, a name that fits nowhere), and a zip holds many thousands.
        if all.enough() {
            break;
        }
        let entry = match zip.by_index(i) {
            Ok(e) => e,
            Err(e) => {
                all.faults.push(fault(format!("file {}", i + 1), format!("It cannot be read: {e}.")));
                break;
            }
        };
        let Ok(name) = entry.name().map(|n| n.into_owned()) else {
            all.faults.push(fault(format!("file {}", i + 1), "Its name cannot be read."));
            continue;
        };
        if litter(&name) {
            continue;
        }
        // A folder's own entry holds nothing.
        if entry.is_dir() {
            if let Err(why) = names::fits(name.trim_end_matches('/')) {
                all.faults.push(fault(names::line(&name, 120), why));
            }
            continue;
        }
        if entry.unix_mode().is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000)) {
            all.faults.push(fault(names::line(&name, 120), "It is a link, not a file."));
            continue;
        }
        if all.takes(&name) {
            all.put(name, entry);
        }
        if all.full() {
            break;
        }
    }
    all.done()
}

/// A folder's files, and those of the folders in it. A link is refused, never followed.
fn folder(dir: &Path, under: &str, deep: usize, all: &mut Gathered) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => return all.faults.push(fault(under.trim_end_matches('/'), format!("It cannot be read: {e}."))),
    };
    let mut entries: Vec<_> = entries.flatten().take(MOST_FILES * 2).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        if all.enough() {
            return;
        }
        // Folders hold no bytes and are no files: without a number of their own a tree of them would never end.
        all.looked += 1;
        if all.looked > MOST_LOOKED {
            all.faults.push(fault("", format!("It holds more than {MOST_LOOKED} files and folders.")));
            all.stop = true;
            return;
        }
        let name = format!("{under}{}", e.file_name().to_string_lossy());
        if litter(&name) {
            continue;
        }
        // Not through a link: `file_type` of an entry says what it is itself.
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            if let Err(why) = names::fits(&name) {
                all.faults.push(fault(names::line(&name, 120), why));
            } else if deep >= 8 {
                all.faults.push(fault(name, "Its folders are more than 8 deep."));
            } else {
                folder(&e.path(), &format!("{name}/"), deep + 1, all);
            }
        } else if !kind.is_file() {
            all.faults.push(fault(names::line(&name, 120), "It is a link or a device, not a file."));
        } else if all.takes(&name) {
            if all.names_only {
                let meta = e.metadata().ok();
                let time = meta.as_ref().and_then(|m| m.modified().ok());
                let time = time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                all.stamp.update(format!("{name}\n{}\n{time}\n", meta.map_or(0, |m| m.len())));
                if name != MANIFEST {
                    all.files.insert(name, Vec::new());
                    continue;
                }
            }
            match std::fs::File::open(e.path()) {
                Ok(f) => all.put(name, f),
                Err(e) => all.faults.push(fault(name, format!("It cannot be read: {e}."))),
            }
        }
        if all.full() {
            return;
        }
    }
}

/// `pet.json` made sense of, and held against the names of the files there are: what it says, or every fault of it.
/// `ours`: it is one of the characters built in.
pub fn parse(json: &[u8], there: &dyn Fn(&str) -> bool, ours: bool) -> Result<Pack, Vec<Fault>> {
    let v: Value = match std::str::from_utf8(json).map(|t| serde_json::from_str(t.trim_start_matches('\u{feff}'))) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(vec![fault(MANIFEST, format!("It is not JSON: {e}."))]),
        Err(_) => return Err(vec![fault(MANIFEST, "It is not UTF-8.")]),
    };
    let mut p = Parser { there, faults: Vec::new() };
    let pack = p.pack(&v, ours);
    match pack {
        Some(pack) if p.faults.is_empty() => Ok(pack),
        _ => {
            p.faults.truncate(MOST_FAULTS);
            Err(p.faults)
        }
    }
}

/// A whole pack held against the rules: what it says, or every fault of it.
pub fn whole(files: &Files, ours: bool) -> Result<Pack, Vec<Fault>> {
    let Some(json) = files.get(MANIFEST) else {
        let deeper = files.keys().find(|k| k.ends_with("/pet.json"));
        let why = match deeper {
            Some(k) => format!("There is none at the top: the pack begins in {}.", k.trim_end_matches("/pet.json")),
            None => "There is none.".into(),
        };
        return Err(vec![fault(MANIFEST, why)]);
    };
    let pack = parse(json, &|f| files.contains_key(f), ours)?;
    let mut faults = unnamed(&pack, files);
    let named = pack.named();
    for file in &named {
        let Some(content) = files.get(*file).filter(|_| file.to_ascii_lowercase().ends_with(".svg")) else { continue };
        match std::str::from_utf8(content) {
            Err(_) => faults.push(fault(*file, "It is not UTF-8.")),
            Ok(text) => {
                if let Err(bad) = crate::svg::check(text) {
                    faults.push(fault(*file, format!("Line {}: {}", bad.line, bad.why)));
                }
            }
        }
    }
    faults.truncate(MOST_FAULTS);
    if faults.is_empty() { Ok(pack) } else { Err(faults) }
}

/// The files of a pack that nothing names and that may not ride along.
fn unnamed(pack: &Pack, files: &Files) -> Vec<Fault> {
    let named = pack.named();
    files
        .keys()
        .filter(|k| *k != MANIFEST && !named.contains(k.as_str()) && !rides_along(k))
        .map(|k| fault(k, "pet.json does not name it. What is not part of the character goes in extra/."))
        .collect()
}

/// A pack looked at ([`glance`]) held against the rules, but for what is in its art.
pub fn outside(files: &Files) -> Result<Pack, Vec<Fault>> {
    let json = files.get(MANIFEST).ok_or_else(|| vec![fault(MANIFEST, "There is none.")])?;
    let pack = parse(json, &|f| files.contains_key(f), false)?;
    let faults = unnamed(&pack, files);
    if faults.is_empty() { Ok(pack) } else { Err(faults) }
}

struct Parser<'a> {
    there: &'a dyn Fn(&str) -> bool,
    faults: Vec<Fault>,
}

impl Parser<'_> {
    fn bad(&mut self, at: &str, why: impl std::fmt::Display) {
        self.faults.push(fault(MANIFEST, format!("{at}: {why}")));
    }

    fn pack(&mut self, v: &Value, ours: bool) -> Option<Pack> {
        let Some(top) = v.as_object() else {
            self.bad("The file", "it is not an object.");
            return None;
        };
        match v["format"].as_u64() {
            Some(n) if n == u64::from(FORMAT) => {}
            Some(n) if n > u64::from(FORMAT) => {
                self.bad("format", format!("{n} needs a newer Code Arena; this one reads {FORMAT}."));
                return None;
            }
            _ => self.bad("format", format!("it must be {FORMAT}.")),
        }
        let id = v["id"].as_str().unwrap_or("").to_string();
        if !names::is_id(&id) {
            self.bad("id", "it must be one word of small letters, digits, - and _, 64 at most.");
        } else if NOT_IDS.contains(&id.as_str()) {
            self.bad("id", format!("{id} is kept for something else."));
        }
        let publisher = v["publisher"].as_str().unwrap_or("").to_string();
        if !v["publisher"].is_null() && !names::is_id(&publisher) {
            self.bad("publisher", "it must be one word of small letters, digits, - and _, 64 at most.");
        } else if publisher == OURS && !ours {
            self.bad("publisher", format!("{OURS} is the publisher of the characters built in alone."));
        }
        let version = v["version"].as_str().unwrap_or("").to_string();
        if !is_version(&version) {
            self.bad("version", "it must be numbers with dots, as \"1.0.0\".");
        }
        let name = Words::read(&v["name"], 40);
        if name.is_none() {
            self.bad("name", "it must be a text, or one for each language ({\"en\": \"…\"}).");
        }
        let canvas = self.canvas(&v["canvas"]);
        let palette = self.palette(&v["palette"]);
        let looks = self.looks(&v["looks"], &palette);
        let sheet = self.sheet(&v["sheet"]);
        let mut unused: Vec<String> =
            top.keys().filter(|k| !KEYS.contains(&k.as_str())).map(|k| names::line(k, 40)).take(MOST_FAULTS).collect();
        let mut reserved = BTreeSet::new();
        for key in RESERVED {
            self.files_in(&v[*key], &mut reserved);
        }
        let states = self.states(&v["states"], sheet.as_ref(), &mut unused);
        let text = |v: &Value, most| names::line(v.as_str().unwrap_or(""), most);
        Some(Pack {
            id,
            publisher,
            version,
            name: name?,
            description: Words::read(&v["description"], 300),
            author: text(if v["author"].is_string() { &v["author"] } else { &v["author"]["name"] }, 80),
            author_url: text(&v["author"]["url"], 200),
            license: text(&v["license"], 80),
            credits: text(&v["credits"], 300),
            canvas: canvas?,
            palette,
            looks,
            sheet,
            states,
            unused,
            reserved,
        })
    }

    fn canvas(&mut self, v: &Value) -> Option<(u32, u32)> {
        let side = |k: &str| v[k].as_u64().filter(|n| CANVAS.contains(n)).map(|n| n as u32);
        let Some(size) = side("width").zip(side("height")) else {
            self.bad("canvas", format!("width and height must be {} to {}.", CANVAS.start(), CANVAS.end()));
            return None;
        };
        if !v["ground"].is_null() && v["ground"].as_u64().is_none_or(|g| g > u64::from(size.1)) {
            self.bad("canvas.ground", "it must be a line of the canvas.");
        }
        Some(size)
    }

    fn list<'v>(&mut self, v: &'v Value, at: &str, most: usize) -> &'v [Value] {
        match v {
            Value::Null => &[],
            Value::Array(all) if all.len() <= most => all,
            Value::Array(_) => {
                self.bad(at, format!("there are more than {most}."));
                &[]
            }
            _ => {
                self.bad(at, "it must be a list.");
                &[]
            }
        }
    }

    fn palette(&mut self, v: &Value) -> Vec<Paint> {
        let mut out: Vec<Paint> = Vec::new();
        for (i, p) in self.list(v, "palette", MOST_PALETTE).iter().enumerate() {
            let at = format!("palette[{i}]");
            let id = p["id"].as_str().unwrap_or("").to_string();
            // `look` is where a person's choice of a look stands, beside the single colours.
            if !names::is_id(&id) || id == "look" || out.iter().any(|o| o.id == id) {
                self.bad(&at, "its id must be a small word of its own (not \"look\").");
                continue;
            }
            let Some(color) = p["color"].as_str().and_then(names::color) else {
                self.bad(&at, "its color must be as #b3202a.");
                continue;
            };
            if out.iter().any(|o| o.color == color) {
                self.bad(&at, format!("{color} is another one's color: the art could not tell them apart."));
                continue;
            }
            let name = Words::read(&p["name"], 40).unwrap_or_else(|| Words(vec![(String::new(), id.clone())]));
            out.push(Paint { id, name, color });
        }
        out
    }

    fn looks(&mut self, v: &Value, palette: &[Paint]) -> Vec<Look> {
        let mut out: Vec<Look> = Vec::new();
        for (i, l) in self.list(v, "looks", MOST_LOOKS).iter().enumerate() {
            let at = format!("looks[{i}]");
            let id = l["id"].as_str().unwrap_or("").to_string();
            if !names::is_id(&id) || out.iter().any(|o| o.id == id) {
                self.bad(&at, "its id must be a small word of its own.");
                continue;
            }
            let mut colors = BTreeMap::new();
            for (k, c) in l["colors"].as_object().into_iter().flatten() {
                match c.as_str().and_then(names::color).filter(|_| palette.iter().any(|p| p.id == *k)) {
                    Some(c) => drop(colors.insert(k.clone(), c)),
                    None => self.bad(&at, format!("{} is no color of the palette, as #b3202a.", names::line(k, 40))),
                }
            }
            let name = Words::read(&l["name"], 40).unwrap_or_else(|| Words(vec![(String::new(), id.clone())]));
            out.push(Look { id, name, colors });
        }
        out
    }

    fn sheet(&mut self, v: &Value) -> Option<Sheet> {
        if v.is_null() {
            return None;
        }
        let number = |v: &Value, most: u32| v.as_u64().filter(|n| (1..=u64::from(most)).contains(n)).map(|n| n as u32);
        let file = self.file(&v["file"], "sheet.file")?;
        if file.to_ascii_lowercase().ends_with(".svg") {
            self.bad("sheet.file", "a sheet is a PNG or a WebP.");
            return None;
        }
        let grid = number(&v["columns"], 256).zip(number(&v["rows"], 256));
        let cell = number(&v["cell"][0], MOST_WIDE).zip(number(&v["cell"][1], MOST_HIGH));
        let Some(((columns, rows), cell)) = grid.zip(cell) else {
            self.bad("sheet", "it needs columns, rows and cell ([width, height]), each 1 or more.");
            return None;
        };
        if columns * cell.0 > MOST_WIDE || rows * cell.1 > MOST_HIGH {
            self.bad("sheet", format!("it is larger than {MOST_WIDE} by {MOST_HIGH}."));
            return None;
        }
        Some(Sheet { file, columns, rows, cell })
    }

    /// A file of the pack named by `v`: there, and one that can be drawn.
    fn file(&mut self, v: &Value, at: &str) -> Option<String> {
        let Some(name) = v.as_str() else {
            self.bad(at, "it must be a file's name.");
            return None;
        };
        let shown = names::line(name, 120);
        if let Err(why) = names::fits(name) {
            self.bad(at, format!("{shown}: {why}"));
            return None;
        }
        let low = name.to_ascii_lowercase();
        if ![".svg", ".png", ".webp"].iter().any(|e| low.ends_with(e)) {
            self.bad(at, format!("{shown} is no SVG, PNG or WebP."));
            return None;
        }
        if !(self.there)(name) {
            self.bad(at, format!("there is no file {shown}."));
            return None;
        }
        Some(name.to_string())
    }

    /// The files of the pack that are named anywhere in a value.
    fn files_in(&mut self, v: &Value, into: &mut BTreeSet<String>) {
        match v {
            Value::String(s) if (self.there)(s) => drop(into.insert(s.clone())),
            Value::Array(all) => all.iter().for_each(|v| self.files_in(v, into)),
            Value::Object(o) => o.values().for_each(|v| self.files_in(v, into)),
            _ => {}
        }
    }

    fn states(&mut self, v: &Value, sheet: Option<&Sheet>, unused: &mut Vec<String>) -> BTreeMap<State, Frames> {
        let mut out = BTreeMap::new();
        for (name, s) in v.as_object().into_iter().flatten() {
            match State::parse(name) {
                None => unused.push(format!("states.{}", names::line(name, 40))),
                Some(state) => {
                    if let Some(f) = self.frames(s, &format!("states.{name}"), sheet) {
                        out.insert(state, f);
                    }
                }
            }
        }
        if v["idle"].is_null() {
            self.bad("states.idle", "every pack needs it.");
        }
        if out.values().map(|f: &Frames| f.art.len()).sum::<usize>() > MOST_IN_ALL {
            self.bad("states", format!("there are more than {MOST_IN_ALL} frames in all."));
        }
        out
    }

    fn frames(&mut self, v: &Value, at: &str, sheet: Option<&Sheet>) -> Option<Frames> {
        let before = self.faults.len();
        let all = self.list(&v["frames"], &format!("{at}.frames"), MOST_FRAMES);
        if all.is_empty() && self.faults.len() == before {
            self.bad(at, "it has no frames.");
        }
        let mut art = Vec::new();
        for (i, f) in all.iter().enumerate() {
            let at = format!("{at}.frames[{i}]");
            match (f.as_u64(), sheet) {
                (Some(n), Some(s)) if n < u64::from(s.columns * s.rows) => art.push(Art::Cell(n as u32)),
                (Some(n), Some(_)) => self.bad(&at, format!("the sheet has no cell {n}.")),
                (Some(_), None) => self.bad(&at, "a number is a cell of a sheet, and there is none."),
                (None, _) => {
                    if let Some(name) = self.file(f, &at) {
                        art.push(Art::File(name));
                    }
                }
            }
        }
        let time = |v: &Value| v.as_u64().filter(|n| FRAME_MS.contains(n)).map(|n| n as u32);
        let ms = match &v["ms"] {
            Value::Array(each) if each.len() == all.len() => each.iter().map(time).collect::<Option<Vec<u32>>>(),
            Value::Array(_) => None,
            Value::Null => Some(vec![200; all.len()]),
            one => time(one).map(|ms| vec![ms; all.len()]),
        };
        if ms.is_none() {
            let (least, most) = (FRAME_MS.start(), FRAME_MS.end());
            self.bad(&format!("{at}.ms"), format!("one time, or one for each frame: {least} to {most} milliseconds."));
        }
        let play = match &v["play"] {
            Value::Null => Some(crate::Play::Loop),
            p => p.as_str().and_then(crate::Play::parse),
        };
        if play.is_none() {
            self.bad(&format!("{at}.play"), "it must be loop, once or rest.");
        }
        let still = if v["still"].is_null() { Some(0) } else { v["still"].as_u64().map(|n| n as usize) };
        if still.is_none_or(|n| n >= all.len().max(1)) {
            self.bad(&format!("{at}.still"), "it must be the number of one of the frames, from 0.");
        }
        (self.faults.len() == before).then_some(Frames { art, ms: ms?, play: play?, still: still? })
    }
}

/// Whether this is a version as extensions have them: numbers with dots, and a word after a `-` or `+`.
fn is_version(v: &str) -> bool {
    let numbers = v.split(['-', '+']).next().unwrap_or("");
    v.len() <= 40
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
        && (1..=3).contains(&numbers.split('.').count())
        && numbers.split('.').all(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
}
