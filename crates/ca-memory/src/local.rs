//! The memory files on this machine, for a session without Arena: the person's (`memory.md` in the config folder, and
//! `~/.code-arena/memory.md`), and this project's (in the data folder, never in the repository). Each memory is a line
//! `- …` the person may edit; they go to Arena when it next answers.

use std::collections::HashSet;

use chrono::NaiveDate;
use std::path::{Path, PathBuf};

/// The most a memory file gives the prompt.
pub const MAX_CHARS: usize = 12_000;

#[derive(Debug, Clone)]
pub struct Files {
    pub person: PathBuf,
    pub home: Option<PathBuf>,
    pub project: PathBuf,
    /// Arena's block, as it last gave it: for a session without Arena.
    pub cache: PathBuf,
}

impl Files {
    pub fn new(config: &Path, data: &Path, home: Option<&Path>, project_root: &Path) -> Self {
        let key = crate::keys::local_key(project_root);
        Files {
            person: config.join("memory.md"),
            home: home.map(|h| h.join(".code-arena").join("memory.md")).filter(|h| *h != config.join("memory.md")),
            project: data.join("memory").join(format!("{key}.md")),
            cache: data.join("memory").join(format!("{key}.arena.json")),
        }
    }

    fn read_file(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .map(|t| {
                t.lines()
                    .filter_map(|l| l.trim_start().strip_prefix("- "))
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The memories, in order: the person's (both files), or this project's.
    pub fn read(&self, person: bool) -> Vec<String> {
        if !person {
            return Self::read_file(&self.project);
        }
        let mut all = Self::read_file(&self.person);
        if let Some(h) = &self.home {
            for m in Self::read_file(h) {
                if !all.contains(&m) {
                    all.push(m);
                }
            }
        }
        all
    }

    /// Adds a memory (one line); `false` when the same is there already.
    pub fn add(&self, person: bool, text: &str) -> std::io::Result<bool> {
        let line = text.replace(['\n', '\r'], " ").trim().to_string();
        if line.is_empty() || self.read(person).iter().any(|m| m.eq_ignore_ascii_case(&line)) {
            return Ok(false);
        }
        let file = if person { &self.person } else { &self.project };
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut text = std::fs::read_to_string(file).unwrap_or_else(|_| {
            if person {
                "# What Code Arena remembers about you (every project)\n\n".into()
            } else {
                "# What Code Arena remembers about this project\n\n".into()
            }
        });
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("- {line}\n"));
        std::fs::write(file, text)?;
        Ok(true)
    }

    /// The memory files and which are the person's, in the order they are read.
    fn each_file(&self) -> Vec<(bool, &Path)> {
        let mut v = vec![(true, self.person.as_path())];
        if let Some(h) = &self.home {
            v.push((true, h.as_path()));
        }
        v.push((false, self.project.as_path()));
        v
    }

    /// Every line of the files with its id and whether it is the person's.
    pub fn with_ids(&self) -> Vec<(String, bool, String)> {
        let mut out: Vec<(String, bool, String)> = Vec::new();
        for (person, path) in self.each_file() {
            for text in Self::read_file(path) {
                let id = id_of(&text);
                if !out.iter().any(|(i, p, _)| *i == id && *p == person) {
                    out.push((id, person, text));
                }
            }
        }
        out
    }

    /// Rewrites the line whose id is `id` to `new` (or takes it out when `new` is `None`), in the file it is in, the
    /// rest of the file as it was. The line's person-ness and old text; `None` when no line has that id any more.
    pub fn rewrite_line(&self, id: &str, new: Option<&str>) -> std::io::Result<Option<(bool, String)>> {
        for (person, path) in self.each_file() {
            let Ok(body) = std::fs::read_to_string(path) else { continue };
            let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
            let at = lines.iter().position(|l| {
                l.trim_start().strip_prefix("- ").map(str::trim).is_some_and(|t| !t.is_empty() && id_of(t) == id)
            });
            let Some(at) = at else { continue };
            let old = lines[at].trim_start().trim_start_matches("- ").trim().to_string();
            match new {
                Some(n) => {
                    let indent: String = lines[at].chars().take_while(|c| c.is_whitespace()).collect();
                    lines[at] = format!("{indent}- {}", n.replace(['\n', '\r'], " ").trim());
                }
                None => {
                    lines.remove(at);
                }
            }
            write_atomic(path, &(lines.join("\n") + "\n"))?;
            return Ok(Some((person, old)));
        }
        Ok(None)
    }

    /// Both as the prompt gives them; empty when there are none.
    pub fn for_prompt(&self) -> String {
        let mut out = String::new();
        for (person, title) in [
            (true, "What you remember about the person (every project)"),
            (false, "What you remember about this project"),
        ] {
            let all = self.read(person);
            if all.is_empty() {
                continue;
            }
            let mut text = all.iter().map(|m| format!("- {m}")).collect::<Vec<_>>().join("\n");
            if text.len() > MAX_CHARS {
                let cut = text.char_indices().take_while(|(i, _)| *i < MAX_CHARS).last().map(|(i, _)| i).unwrap_or(0);
                text.truncate(cut);
                text.push_str("\n… (cut: the file is longer)");
            }
            out.push_str(&format!("\n# {title}\n\n{text}\n"));
        }
        out
    }

    /// The files, gone to Arena: kept beside as `.imported`.
    pub fn imported(&self) {
        for f in [Some(&self.person), self.home.as_ref(), Some(&self.project)].into_iter().flatten() {
            if !f.exists() {
                continue;
            }
            let done = f.with_extension("md.imported");
            let before = std::fs::read_to_string(&done).unwrap_or_default();
            let now = std::fs::read_to_string(f).unwrap_or_default();
            if std::fs::write(&done, before + &now).is_ok() {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    /// The memories that share words with a question, best first (what recall is without Arena): each line is a section
    /// of its own for the ranker.
    pub fn find(&self, query: &str, besides: &[String], most: usize, strict: bool) -> Vec<String> {
        self.find_at(query, besides, most, Opts::now().strict(strict))
    }

    /// [`Files::find`] with what ranks: the day, and whether a weak match is better than none.
    pub fn find_at(&self, query: &str, besides: &[String], most: usize, opts: Opts) -> Vec<String> {
        let found = self.find_pass(query, besides, most, &opts, false);
        if found.is_empty() && opts.partial && !opts.strict {
            return self.find_pass(query, besides, most, &opts, true);
        }
        found
    }

    fn find_pass(&self, query: &str, besides: &[String], most: usize, opts: &Opts, partial: bool) -> Vec<String> {
        let q = Query::new(query).strict(opts.strict).partial(partial);
        let lines: Vec<String> =
            self.read(true).into_iter().chain(self.read(false)).filter(|m| !besides.contains(m)).collect();
        let cands: Vec<(Hit, usize)> = lines
            .iter()
            .map(|m| {
                let mut hit = Hit::default();
                q.scan(&m.to_lowercase(), false, &mut hit);
                (hit, m.len())
            })
            .collect();
        let w = q.weights(cands.iter().map(|c| &c.0));
        let mut scored: Vec<(f64, &String)> = lines
            .iter()
            .zip(&cands)
            .filter_map(|(m, (hit, len))| q.rank(hit, *len, &w, &Meta::default(), opts).map(|s| (s, m)))
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        scored.into_iter().take(most).map(|(_, m)| m.clone()).collect()
    }
}

/// A memory's short id: 8 hex digits of the FNV-1a hash of its words in lower case with one space between (the same
/// on every machine and in every version, and the same for a line written with other spacing).
pub fn id_of(text: &str) -> String {
    let norm = text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut h: u32 = 0x811c_9dc5;
    for b in norm.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// Writes a file whole through a temporary file beside it, which then takes its place (a reader sees the old text or the
/// new, never half).
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// What Arena last gave this project: its note, the ids the note holds and every memory it may read, so that a start
/// without Arena prompts and lists what Arena would.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cache {
    pub note: Option<String>,
    pub in_note: Vec<String>,
    pub memories: Vec<ca_arena::memory::Memory>,
}

impl Cache {
    pub fn read(path: &Path) -> Cache {
        let Some(v) =
            std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return Cache::default();
        };
        let text = |m: &serde_json::Value, k: &str| m[k].as_str().unwrap_or_default().to_string();
        Cache {
            note: v["note"].as_str().filter(|n| !n.trim().is_empty()).map(str::to_string),
            in_note: v["in_note"]
                .as_array()
                .map(|a| a.iter().filter_map(|i| i.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            memories: v["memories"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|m| ca_arena::memory::Memory {
                            id: text(m, "id"),
                            text: text(m, "text"),
                            scope: text(m, "scope"),
                            kind: text(m, "kind"),
                            project: m["project"].as_str().map(str::to_string),
                            pinned: m["pinned"].as_bool().unwrap_or(false),
                            mine: m["mine"].as_bool().unwrap_or(false),
                        })
                        .filter(|m| !m.id.is_empty() && !m.text.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn write(&self, path: &Path) {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let memories: Vec<serde_json::Value> = self
            .memories
            .iter()
            .map(|m| {
                serde_json::json!({"id": m.id, "text": m.text, "scope": m.scope, "kind": m.kind, "project": m.project,
                    "pinned": m.pinned, "mine": m.mine})
            })
            .collect();
        let _ = std::fs::write(
            path,
            serde_json::json!({"note": self.note, "in_note": self.in_note, "memories": memories}).to_string(),
        );
    }
}

/// The most a section's snippet has, its label included.
pub const SNIPPET_CHARS: usize = 400;

/// What ranks a search besides the words: the day (a memory kept lately counts for more), and how strict it is.
#[derive(Debug, Clone, Copy)]
pub struct Opts {
    pub today: NaiveDate,
    /// Every word of the question must be in a memory (a short question).
    pub strict: bool,
    /// A memory with one word of a long question is better than none (the model's own search).
    pub partial: bool,
    /// Rank as before idf, recency and types (the old ranker, to compare the new one with).
    #[cfg(test)]
    pub(crate) old: bool,
}

impl Opts {
    pub fn at(today: NaiveDate) -> Self {
        Opts {
            today,
            strict: false,
            partial: false,
            #[cfg(test)]
            old: false,
        }
    }

    pub fn now() -> Self {
        Self::at(chrono::Local::now().date_naive())
    }

    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    pub fn partial(mut self, partial: bool) -> Self {
        self.partial = partial;
        self
    }
}

/// What a memory is, when its file says: its type and the day it was kept.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub kind: Option<String>,
    pub updated: Option<NaiveDate>,
}

/// The words of a question, as stems, for ranking sections.
pub struct Query {
    stems: Vec<String>,
    /// Every stem must be in a section (a short question).
    strict: bool,
    /// One stem is enough (when nothing holds more).
    partial: bool,
    /// The question asks for how things are to be done (always, never, prefer...): what the person corrected counts more.
    imperative: bool,
}

/// What one section holds of a question's stems.
#[derive(Default)]
struct Hit {
    /// Bit `i`: stem `i` is in the section's text.
    text: u64,
    /// Bit `i`: stem `i` is in its heading.
    head: u64,
    /// Words of the section that are stems of the question.
    count: usize,
}

/// How much each stem tells: a stem few sections hold counts more than one most sections hold.
struct Weights {
    /// By stem: `0.5` for the most common to `1.5` for the rarest of the question's stems.
    by_stem: Vec<f64>,
}

/// Words that ask for a way of doing things.
const IMPERATIVE: &[&str] = &[
    "always",
    "never",
    "prefer",
    "prefers",
    "preferred",
    "avoid",
    "must",
    "should",
    "shouldn't",
    "don't",
    "dont",
    "stop",
    "instead",
    "rather",
    "only",
    "not",
    "remember",
    "convention",
    "style",
];

/// How long a memory's boost for being recent lasts: it halves in this many days.
const HALF_LIFE_DAYS: f64 = 90.0;

impl Query {
    pub fn new(question: &str) -> Self {
        let mut stems: Vec<String> = Vec::new();
        for w in words(question) {
            let s = stem(&w).to_string();
            if !stems.contains(&s) && stems.len() < 64 {
                stems.push(s);
            }
        }
        stems.sort();
        let lower = question.to_lowercase();
        let imperative = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).any(|w| IMPERATIVE.contains(&w));
        Query { stems, strict: false, partial: false, imperative }
    }

    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    pub fn partial(mut self, partial: bool) -> Self {
        self.partial = partial;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    /// Adds what `lower` (lower case) holds of the stems to `hit`.
    fn scan(&self, lower: &str, heading: bool, hit: &mut Hit) {
        for w in lower.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
            if w.len() < 2 {
                continue;
            }
            if let Ok(i) = self.stems.binary_search_by(|s| s.as_str().cmp(stem(w))) {
                hit.text |= 1 << i;
                if heading {
                    hit.head |= 1 << i;
                }
                hit.count += 1;
            }
        }
    }

    /// What each stem tells, from how many of the candidates hold it: all of them, matching or not.
    fn weights<'a>(&self, hits: impl Iterator<Item = &'a Hit>) -> Weights {
        let mut df = vec![0usize; self.stems.len()];
        let mut n = 0usize;
        for h in hits {
            n += 1;
            for (i, d) in df.iter_mut().enumerate() {
                if (h.text >> i) & 1 == 1 {
                    *d += 1;
                }
            }
        }
        let idf: Vec<f64> =
            df.iter().map(|d| (1.0 + (n as f64 - *d as f64 + 0.5) / (*d as f64 + 0.5)).ln().max(0.0)).collect();
        let top = idf.iter().copied().fold(0.0, f64::max);
        let by_stem = idf.iter().map(|i| if top > 0.0 { 0.5 + i / top } else { 1.0 }).collect();
        Weights { by_stem }
    }

    /// Whether a section is about the question at all: no stem is no; every stem when strict; half of them or one in
    /// the heading, unless a weak match is welcome.
    fn about(&self, hit: &Hit) -> bool {
        let matched = hit.text.count_ones() as usize;
        let head = hit.head.count_ones() as usize;
        !(matched == 0
            || (self.strict && matched < self.stems.len())
            || (!self.partial && matched * 2 < self.stems.len() && head == 0))
    }

    /// A section's score, `None` when it is not about the question. The stems it holds, each by what it tells (a rare
    /// word before a common one), both terms before one, the heading's words counting more, a short section before a
    /// long one; a memory kept lately above an old one; what the person corrected above the rest when the question
    /// asks how things are to be done.
    fn rank(&self, hit: &Hit, len: usize, w: &Weights, meta: &Meta, opts: &Opts) -> Option<f64> {
        #[cfg(test)]
        if opts.old {
            return self.score(hit, len);
        }
        if !self.about(hit) {
            return None;
        }
        let matched = hit.text.count_ones() as usize;
        let tell =
            |bits: u64| -> f64 { (0..self.stems.len()).filter(|i| (bits >> i) & 1 == 1).map(|i| w.by_stem[i]).sum() };
        let both = if matched >= 2 { 5.0 } else { 0.0 };
        let base = tell(hit.text) * 10.0
            + both
            + tell(hit.head) * 4.0
            + hit.count.min(5) as f64 * 0.1
            + 1.0 / (1.0 + (1.0 + len as f64 / 200.0).ln());
        let recent = meta.updated.map_or(1.0, |u| {
            let days = (opts.today - u).num_days().max(0) as f64;
            1.0 + 0.2 * 0.5f64.powf(days / HALF_LIFE_DAYS)
        });
        let kind = match meta.kind.as_deref() {
            Some("feedback" | "user") if self.imperative => 1.15,
            _ => 1.0,
        };
        Some(base * recent * kind)
    }

    /// The ranker as it was before: every stem alike, no day, no type. Kept to compare the new one with.
    #[cfg(test)]
    fn score(&self, hit: &Hit, len: usize) -> Option<f64> {
        let matched = hit.text.count_ones() as usize;
        let head = hit.head.count_ones() as usize;
        if matched == 0 || (self.strict && matched < self.stems.len()) || (matched * 2 < self.stems.len() && head == 0)
        {
            return None;
        }
        let both = if matched >= 2 { 5.0 } else { 0.0 };
        Some(
            matched as f64 * 10.0
                + both
                + head as f64 * 4.0
                + hit.count.min(5) as f64 * 0.1
                + 1.0 / (1.0 + (1.0 + len as f64 / 200.0).ln()),
        )
    }
}

/// The indices of `texts` that bear on a query, best first: as recall ranks them, and, when none holds enough of its
/// words, the best that hold one.
pub fn rank_texts(query: &str, texts: &[String], today: NaiveDate) -> Vec<usize> {
    let opts = Opts::at(today);
    for partial in [false, true] {
        let q = Query::new(query).partial(partial);
        if q.is_empty() {
            return Vec::new();
        }
        let hits: Vec<Hit> = texts
            .iter()
            .map(|t| {
                let mut h = Hit::default();
                q.scan(&t.to_lowercase(), false, &mut h);
                h
            })
            .collect();
        let w = q.weights(hits.iter());
        let mut scored: Vec<(f64, usize)> = hits
            .iter()
            .enumerate()
            .filter_map(|(i, h)| q.rank(h, texts[i].len(), &w, &Meta::default(), &opts).map(|s| (s, i)))
            .collect();
        if !scored.is_empty() {
            scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            return scored.into_iter().map(|(_, i)| i).collect();
        }
    }
    Vec::new()
}

/// A word without its ending (s, es, ed, ing, ion, ment, ly), when three letters or more are left.
pub fn stem(w: &str) -> &str {
    for suffix in ["ing", "ions", "ion", "ment", "ed", "es", "ly", "s"] {
        if let Some(r) = w.strip_suffix(suffix)
            && r.chars().count() >= 3
            && (suffix != "es" || ["s", "x", "z", "ch", "sh"].iter().any(|e| r.ends_with(e)))
        {
            // "running" and "stopped" lose their doubled letter too.
            if matches!(suffix, "ing" | "ed") {
                let mut c = r.chars().rev();
                if let (Some(a), Some(b)) = (c.next(), c.next())
                    && a == b
                    && !matches!(a, 'l' | 's' | 'e' | 'o')
                    && r.chars().count() >= 4
                {
                    return &r[..r.len() - a.len_utf8()];
                }
            }
            return r;
        }
    }
    w
}

/// A section found: where it is, what it says (cut), and what its file says it is (`(feedback, 3d ago)`, or nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub label: String,
    pub words: String,
    pub tag: String,
}

impl Found {
    /// `label: words`, as it is kept to give each section once.
    pub fn plain(&self) -> String {
        format!("{}: {}", self.label, self.words)
    }

    /// The section cut so that it shows in `room` characters, or `None` when that leaves too few words to be worth it.
    pub fn fit(mut self, room: usize) -> Option<Found> {
        let tag = if self.tag.is_empty() { 0 } else { self.tag.chars().count() + 1 };
        let words_room = room.checked_sub(self.label.chars().count() + 2 + tag)?;
        if words_room < 60 {
            return None;
        }
        let mut cut: String = self.words.chars().take(words_room - 1).collect();
        self.words = format!("{cut}…");
        while self.shown().len() > room && !cut.is_empty() {
            cut.pop();
            self.words = format!("{cut}…");
        }
        Some(self)
    }

    /// `label: (type, age) words`, as the model reads it.
    pub fn shown(&self) -> String {
        if self.tag.is_empty() { self.plain() } else { format!("{}: {} {}", self.label, self.tag, self.words) }
    }
}

/// One section of a file, before it is ranked.
struct Section {
    file: usize,
    from: usize,
    to: usize,
    head: String,
    hit: Hit,
    len: usize,
}

/// The sections of `.remember/` (not MEMORY.md while the prompt holds it whole) that bear on a question, best first, as
/// `file § heading: its words` snippets of at most [`SNIPPET_CHARS`], not those `besides` already given.
pub fn search_sections(
    folder: &Path,
    main_whole: bool,
    question: &str,
    besides: &[String],
    most: usize,
    strict: bool,
) -> Vec<String> {
    let found = search_sections_at(folder, main_whole, question, besides, most, Opts::now().strict(strict));
    found.iter().map(Found::plain).collect()
}

/// [`search_sections`] on a given day, each with what its file says it is. A weak match (one word of a long question)
/// is given when `opts.partial` is set and nothing holds more.
pub fn search_sections_at(
    folder: &Path,
    main_whole: bool,
    question: &str,
    besides: &[String],
    most: usize,
    opts: Opts,
) -> Vec<Found> {
    ranked_sections(folder, main_whole, question, besides, most, &opts)
}

fn ranked_sections(
    folder: &Path,
    main_whole: bool,
    question: &str,
    besides: &[String],
    most: usize,
    opts: &Opts,
) -> Vec<Found> {
    let q = Query::new(question).strict(opts.strict).partial(false);
    if q.is_empty() || most == 0 {
        return Vec::new();
    }
    let first = pass(folder, main_whole, &q, besides, most, opts);
    if !first.is_empty() || !opts.partial || opts.strict {
        return first;
    }
    // Nothing holds half the words: the best that holds one.
    let q = Query::new(question).strict(false).partial(true);
    pass(folder, main_whole, &q, besides, most, opts)
}

fn pass(folder: &Path, main_whole: bool, q: &Query, besides: &[String], most: usize, opts: &Opts) -> Vec<Found> {
    // Every section of every file, scanned once.
    let mut files: Vec<(String, String, Meta, String)> = Vec::new();
    for file in crate::project::markdown_files(folder) {
        let rel = file.strip_prefix(folder).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if main_whole && rel == crate::project::MAIN {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let front = crate::typed::parse(&text);
        // The front matter is what a file says of itself, not a section of it.
        let text = crate::typed::body(&text).to_string();
        let meta = Meta {
            kind: front.kind.clone(),
            updated: front.updated.as_deref().and_then(|u| NaiveDate::parse_from_str(u, "%Y-%m-%d").ok()),
        };
        let tag = crate::typed::tag(&front, opts.today);
        files.push((rel, text, meta, tag));
    }
    let mut sections: Vec<Section> = Vec::new();
    for (fi, (rel, text, _, _)) in files.iter().enumerate() {
        let lines: Vec<&str> = text.lines().collect();
        let mut start = 0;
        let mut head = rel.clone();
        let mut hit = Hit::default();
        let mut len = 0;
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with('#') {
                sections.push(Section {
                    file: fi,
                    from: start,
                    to: i,
                    head: head.clone(),
                    hit: std::mem::take(&mut hit),
                    len,
                });
                len = 0;
                start = i + 1;
                head = line.trim_start_matches('#').trim().to_string();
                q.scan(&head.to_lowercase(), true, &mut hit);
            } else {
                q.scan(&line.to_lowercase(), false, &mut hit);
                len += line.len() + 1;
            }
        }
        sections.push(Section { file: fi, from: start, to: lines.len(), head, hit, len });
    }
    let w = q.weights(sections.iter().map(|s| &s.hit));
    let mut scored: Vec<(f64, &Section)> =
        sections.iter().filter_map(|s| q.rank(&s.hit, s.len, &w, &files[s.file].2, opts).map(|r| (r, s))).collect();
    // Best first; the same score by file and place, never by the order the files were listed in.
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0).then_with(|| (&files[a.1.file].0, a.1.from).cmp(&(&files[b.1.file].0, b.1.from)))
    });
    let mut out = Vec::new();
    for (_, s) in scored {
        let (rel, text, _, tag) = &files[s.file];
        let lines: Vec<&str> = text.lines().collect();
        let f = snippet(rel, &s.head, &lines[s.from..s.to], q, tag);
        if !besides.contains(&f.plain()) {
            out.push(f);
            if out.len() >= most {
                break;
            }
        }
    }
    out
}

/// `file § heading: words`, from the section's first line that holds a word asked for, cut at the limit (the tag, when
/// there is one, is part of what fits).
fn snippet(file: &str, heading: &str, body: &[&str], q: &Query, tag: &str) -> Found {
    let label = if heading == file {
        format!("{}/{file}", crate::project::FOLDER)
    } else {
        format!("{}/{file} § {heading}", crate::project::FOLDER)
    };
    let first = body
        .iter()
        .position(|l| {
            let mut h = Hit::default();
            q.scan(&l.to_lowercase(), false, &mut h);
            h.text != 0
        })
        .unwrap_or(0);
    let words: String = body[first..].iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    let room = SNIPPET_CHARS
        .saturating_sub(label.chars().count() + 2 + if tag.is_empty() { 0 } else { tag.chars().count() + 1 });
    let words = if words.chars().count() <= room {
        words
    } else {
        let cut: String = words.chars().take(room.saturating_sub(1)).collect();
        format!("{cut}…")
    };
    Found { label, words, tag: tag.to_string() }
}

const COMMON: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "what", "which", "how", "are", "was", "were", "has", "have",
    "its", "into", "about", "when", "where", "who", "why", "does", "did", "can", "not", "but", "you", "your", "they",
    "their", "there", "our", "all", "use", "please", "is", "it", "to", "of", "in", "on", "we", "do", "be", "as", "at",
    "by", "an", "or", "if", "so", "no", "me", "my", "us", "up", "he", "ok", "am",
];

/// The words that carry meaning, in lower case.
pub fn words(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .filter(|w| w.chars().count() >= 2 && !COMMON.contains(w))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_once_read_back_found_by_words_and_imported() {
        let d = tempfile::tempdir().expect("temp");
        let f = Files::new(&d.path().join("config"), &d.path().join("data"), None, &d.path().join("repo"));
        assert!(f.add(false, "The tests run with cargo nextest, not cargo test").expect("add"));
        assert!(!f.add(false, "the tests run with cargo nextest, not cargo test").expect("again"));
        assert!(f.add(true, "Answers in short sentences").expect("add"));
        assert_eq!(f.read(false), vec!["The tests run with cargo nextest, not cargo test"]);
        let p = f.for_prompt();
        assert!(p.contains("# What you remember about the person (every project)\n\n- Answers in short sentences"));
        assert!(p.contains("# What you remember about this project"));
        assert_eq!(
            f.find("how do I run the tests?", &[], 5, false),
            vec!["The tests run with cargo nextest, not cargo test"]
        );
        assert!(f.find("deploy the website", &[], 5, false).is_empty());
        f.imported();
        assert!(f.read(false).is_empty() && f.read(true).is_empty());
        assert!(f.project.with_extension("md.imported").exists());
    }
}
