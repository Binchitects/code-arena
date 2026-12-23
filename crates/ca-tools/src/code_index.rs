//! The index of a folder's code: each file's symbols (kind, qualified name, lines, signature, doc line), what it
//! imports, the names it uses and the words to find it by. It is kept between runs in `<data>/index/<hash>.bin`
//! (only the person may read it) and brought up to date by a walk of the folder: a file whose size and change time
//! are as they were is not read, one whose text hashes as it did is not parsed again, and a secret's file is
//! never read past what shows it is one. Go to Symbol in Workspace, the agent's `code_search`, `code_symbol` and
//! `code_outline`, `code-arena index` and `code-arena search` all read it.

pub mod affected;
pub mod parse;
pub mod tools;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use parse::{Sym, declarations, is_test, rank, score};

/// Files larger than this are not read (generated or minified ones, mostly).
pub const LARGEST: u64 = 1 << 20;

/// What a kept file starts with, and the version of what follows: another is read as no index at all.
const MAGIC: &[u8; 4] = b"CAIX";
const VERSION: u32 = 1;

/// What is kept of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub size: u64,
    /// Its change time when read, in nanoseconds since 1970.
    pub modified: u64,
    /// Its bytes' FNV-1a hash.
    pub hash: u64,
    /// A secret's file (by its name or its text): nothing else of it is kept.
    pub secret: bool,
    /// Not text, or not readable: nothing else of it is kept (and it is not read again until it changes).
    pub unread: bool,
    pub symbols: Vec<Sym>,
    pub imports: Vec<String>,
    /// The identifiers it uses, sorted.
    pub names: Vec<String>,
    /// Its search words (identifiers' lower-case parts), sorted.
    pub words: Vec<String>,
}

impl Entry {
    /// A file read and parsed: `rel` is its path in the folder (its language is known by it).
    pub fn of(rel: &str, text: &str, size: u64, modified: u64) -> Self {
        let hash = fnv(text.as_bytes());
        if parse::secret_text(text) {
            return Entry { size, modified, hash, secret: true, ..Entry::default() };
        }
        let (names, words) = parse::names_and_words(text);
        Entry {
            size,
            modified,
            hash,
            secret: false,
            unread: false,
            symbols: declarations(rel, text),
            imports: parse::imports(rel, text),
            names,
            words,
        }
    }
}

/// How a sync went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Synced {
    /// Every file was looked at (it was not cut by its time).
    pub whole: bool,
    /// Something was read again, added or removed.
    pub changed: bool,
}

/// What the index holds now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub files: usize,
    pub symbols: usize,
    /// The last sync looked at every file.
    pub whole: bool,
    /// Turned off for this run (`/index off`).
    pub off: bool,
}

/// One folder's index.
pub struct CodeIndex {
    root: PathBuf,
    /// Where it is kept; `None` keeps it in memory only.
    file: Option<PathBuf>,
    held: Mutex<Held>,
    /// One sync at a time: a second waits for the first and then finds little to do.
    syncing: Mutex<()>,
    off: AtomicBool,
}

impl std::fmt::Debug for CodeIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeIndex").field("root", &self.root).field("file", &self.file).finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Held {
    files: HashMap<String, Arc<Entry>>,
    /// The kept file was read (or there was none to read).
    loaded: bool,
    whole: bool,
    synced: Option<Instant>,
}

/// The kept file's body: written from borrowed entries, read back as owned ones (the same bytes).
#[derive(Serialize)]
struct Writing<'a> {
    root: &'a str,
    files: Vec<(&'a String, &'a Entry)>,
}

#[derive(Deserialize)]
struct Reading {
    root: String,
    files: Vec<(String, Entry)>,
}

impl CodeIndex {
    pub fn new(root: &Path, file: Option<PathBuf>) -> Self {
        CodeIndex {
            root: root.to_path_buf(),
            file,
            held: Mutex::new(Held::default()),
            syncing: Mutex::new(()),
            off: AtomicBool::new(false),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where it is kept, when it is.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Turns it off or on for this run: off, it is not synced and the tools say so.
    pub fn set_off(&self, off: bool) {
        self.off.store(off, Ordering::Relaxed);
    }

    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::Relaxed)
    }

    pub fn state(&self) -> State {
        let h = self.held();
        State {
            files: h.files.values().filter(|e| !e.secret && !e.unread).count(),
            symbols: h.files.values().map(|e| e.symbols.len()).sum(),
            whole: h.whole,
            off: self.is_off(),
        }
    }

    /// The kept file read in, once: what it holds is the index until a sync looks at the folder.
    pub fn load(&self) {
        if self.held().loaded {
            return;
        }
        let files = self.file.as_deref().map(|f| self.read(f)).unwrap_or_default();
        let mut h = self.held();
        if !h.loaded {
            h.loaded = true;
            h.files = files.into_iter().map(|(k, v)| (k, Arc::new(v))).collect();
        }
    }

    /// The entries of a kept file; none when it is missing, damaged, of another version or of another folder.
    fn read(&self, file: &Path) -> Vec<(String, Entry)> {
        let Ok(bytes) = std::fs::read(file) else { return Vec::new() };
        let Some(body) = bytes.strip_prefix(MAGIC.as_slice()) else { return Vec::new() };
        let (version, body) = body.split_at(body.len().min(4));
        if version != VERSION.to_le_bytes() {
            return Vec::new();
        }
        match bincode::deserialize::<Reading>(body) {
            Ok(r) if r.root == self.root.to_string_lossy() => r.files,
            _ => Vec::new(),
        }
    }

    /// The index kept in its file (written whole beside it, then put in its place), readable by the person only.
    fn save(&self, files: &HashMap<String, Arc<Entry>>) -> std::io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let root = self.root.to_string_lossy();
        let mut list: Vec<(&String, &Entry)> = files.iter().map(|(k, v)| (k, v.as_ref())).collect();
        list.sort_by(|a, b| a.0.cmp(b.0));
        let body = bincode::serialize(&Writing { root: &root, files: list }).map_err(std::io::Error::other)?;
        let dir = file.parent().unwrap_or(Path::new("."));
        private_dir(dir)?;
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        {
            use std::io::Write;
            let mut f = private_file(&tmp)?;
            f.write_all(MAGIC)?;
            f.write_all(&VERSION.to_le_bytes())?;
            f.write_all(&body)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, file).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// Everything forgotten (its file too), then the folder read again whole.
    pub fn rebuild(&self) -> Synced {
        {
            let _one = self.syncing.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(f) = &self.file {
                let _ = std::fs::remove_file(f);
            }
            let mut h = self.held();
            *h = Held { loaded: true, ..Held::default() };
        }
        self.sync(None)
    }

    /// Synced unless the last whole sync is younger than `fresh`.
    pub fn sync_if_older(&self, fresh: Duration) -> Synced {
        {
            let h = self.held();
            if h.whole && h.synced.is_some_and(|t| t.elapsed() <= fresh) {
                return Synced { whole: true, changed: false };
            }
        }
        self.sync(None)
    }

    /// The folder walked (git's ignores kept) and the files changed since read again, for at most `budget`; what
    /// was not reached in time is kept as it was. Kept in its file when anything changed.
    pub fn sync(&self, budget: Option<Duration>) -> Synced {
        if self.is_off() {
            return Synced { whole: true, changed: false };
        }
        let _one = self.syncing.lock().unwrap_or_else(|e| e.into_inner());
        self.load();
        let started = Instant::now();
        let had: HashMap<String, Arc<Entry>> = self.held().files.clone();
        let mut files: HashMap<String, Arc<Entry>> = HashMap::with_capacity(had.len());
        let (mut whole, mut changed) = (true, false);
        for e in walker(&self.root).flatten() {
            if budget.is_some_and(|b| started.elapsed() > b) {
                whole = false;
                break;
            }
            if !e.file_type().is_some_and(|t| t.is_file()) || parse::lang_of(e.path()).is_none() {
                continue;
            }
            let Ok(rel) = e.path().strip_prefix(&self.root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let Ok(meta) = e.metadata() else { continue };
            if meta.len() > LARGEST {
                continue;
            }
            let (size, modified) = (meta.len(), stamp(&meta));
            let was = had.get(&rel);
            if let Some(was) = was.filter(|w| w.size == size && w.modified == modified) {
                files.insert(rel, was.clone());
                continue;
            }
            changed = true;
            if parse::secret_name(&rel) {
                files.insert(rel, Arc::new(Entry { size, modified, secret: true, ..Entry::default() }));
                continue;
            }
            let unread = || Arc::new(Entry { size, modified, unread: true, ..Entry::default() });
            let Ok(bytes) = std::fs::read(e.path()) else {
                files.insert(rel, unread());
                continue;
            };
            let hash = fnv(&bytes);
            if let Some(was) = was.filter(|w| w.hash == hash && !w.secret && !w.unread) {
                files.insert(rel, Arc::new(Entry { size, modified, ..(**was).clone() }));
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                files.insert(rel, unread());
                continue;
            };
            files.insert(rel.clone(), Arc::new(Entry::of(&rel, &text, size, modified)));
        }
        if whole {
            changed |= had.keys().any(|k| !files.contains_key(k));
        } else {
            for (k, v) in had {
                files.entry(k).or_insert(v);
            }
        }
        if changed {
            let _ = self.save(&files);
        }
        let mut h = self.held();
        if changed {
            h.files = files;
        }
        h.whole = whole;
        h.synced = Some(Instant::now());
        Synced { whole, changed }
    }

    /// The files as they are now, to read without holding the index (a sync meanwhile does not change them).
    pub fn files(&self) -> HashMap<String, Arc<Entry>> {
        self.held().files.clone()
    }

    /// Reads the files in place, the index held meanwhile: for quick looks (ranking), never for reading the disk.
    pub fn with<R>(&self, f: impl FnOnce(&HashMap<String, Arc<Entry>>) -> R) -> R {
        f(&self.held().files)
    }

    /// One file's entry, when it is indexed.
    pub fn entry(&self, rel: &str) -> Option<Arc<Entry>> {
        self.held().files.get(rel).cloned()
    }
}

/// The folder walked as Quick Open's files are: git's ignores kept, `.git` left out.
pub fn walker(root: &Path) -> ignore::Walk {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
}

/// A file's change time in nanoseconds since 1970 (0 when the system does not say).
fn stamp(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64)
}

/// FNV-1a over bytes, as the IDE's backups name their folders.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Where a folder's index is kept under the data folder.
pub fn store_file(data: &Path, root: &Path) -> PathBuf {
    data.join("index").join(format!("{:016x}.bin", fnv(root.to_string_lossy().as_bytes())))
}

/// The one index of a folder in this run, kept under `data` when given: the IDE's symbols and the agent's tools
/// share it.
pub fn shared(root: &Path, data: Option<&Path>) -> Arc<CodeIndex> {
    type Key = (PathBuf, Option<PathBuf>);
    static ALL: OnceLock<Mutex<HashMap<Key, Arc<CodeIndex>>>> = OnceLock::new();
    let file = data.map(|d| store_file(d, root));
    let mut all = ALL.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    all.entry((root.to_path_buf(), file.clone())).or_insert_with(|| Arc::new(CodeIndex::new(root, file))).clone()
}

/// A folder only the person may open (made so, when it is new).
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

/// A new file only the person may read or write (made so as it is made, not after).
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

#[cfg(test)]
mod tests;
