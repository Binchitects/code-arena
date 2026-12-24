//! What the session has read of each file, so that a rewrite from memory is refused and an edit on a file that
//! changed since is said so. Shared by the session and its sub-agents (a [`crate::Context`] is cloned with it).
//!
//! The last few texts of each file are kept too, each under a tag of its own, with the lines of it the model was
//! shown: what an edit by line number refers to, followed exactly through our own edits ([`Splice`]).

use std::collections::HashMap;
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::Owner;

/// Texts kept of one file, at most.
const TEXTS: usize = 4;
/// What all texts kept hold together, at most, in bytes.
const TEXTS_BYTES: usize = 32 * 1024 * 1024;
/// A text longer than this is not kept, and has no tag.
pub const TEXT_MOST: usize = 4 * 1024 * 1024;

/// How much of a file the model has seen, as the file is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// Never read in this session.
    No,
    /// Some lines of it.
    Part,
    /// All of it.
    Whole,
    /// Read, but the file is not as it was then.
    Changed,
}

#[derive(Debug, Clone)]
struct Seen {
    mtime: Option<SystemTime>,
    len: u64,
    /// Line ranges read (first, last), from 1, apart and in order.
    spans: Vec<(usize, usize)>,
    all: bool,
    /// The file's lines when they were last counted by a read; `usize::MAX` where only a write is known.
    total: usize,
}

/// The files read, by their real paths.
#[derive(Debug, Default)]
pub struct ReadStamps {
    files: Mutex<HashMap<PathBuf, Seen>>,
    texts: Mutex<Texts>,
    /// The sources of notebooks' cells the model was shown or wrote, each by its hash, and whether it had it whole.
    cells: Mutex<HashMap<PathBuf, HashMap<u64, bool>>>,
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Lines `first..=last` of a text (none of them, `last` before `first`: a place before `first`) that an edit replaced,
/// and by how much the lines after them moved. `whole`: the edit gave its new lines whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splice {
    pub first: usize,
    pub last: usize,
    pub delta: isize,
    pub whole: bool,
}

/// The splices of an edit that put, in `text`, each `new` where the bytes `start..end` were (in order, apart).
pub fn splices(text: &str, cuts: &[(usize, usize, &str)]) -> Vec<Splice> {
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line = |at: usize| starts.partition_point(|s| *s <= at);
    let begins = |at: usize| starts.binary_search(&at).is_ok();
    let breaks = |s: &str| s.matches('\n').count();
    let mut out: Vec<Splice> = Vec::new();
    for &(start, end, new) in cuts {
        let to_end = end == text.len();
        let s = if begins(start) && (begins(end) || to_end) && (new.is_empty() || new.ends_with('\n') || to_end) {
            let (first, last) = (line(start), if begins(end) { line(end) - 1 } else { line(end) });
            let lines = breaks(new) + usize::from(!new.is_empty() && !new.ends_with('\n'));
            Splice { first, last, delta: lines as isize - (last + 1 - first) as isize, whole: true }
        } else if start == end && to_end && (new.starts_with('\n') || new.starts_with("\r\n")) {
            // Lines after a last line that has no line break of its own.
            Splice { first: line(start) + 1, last: line(start), delta: breaks(new) as isize, whole: true }
        } else {
            let last = if end > start && begins(end) && new.ends_with('\n') { line(end) - 1 } else { line(end) };
            let delta = breaks(new) as isize - breaks(&text[start..end]) as isize;
            Splice { first: line(start), last, delta, whole: false }
        };
        match out.last_mut() {
            Some(p) if s.first <= p.last => {
                p.last = p.last.max(s.last);
                p.delta += s.delta;
                p.whole &= s.whole;
            }
            _ => out.push(s),
        }
    }
    out
}

/// Where lines `a..=b` are after an edit; `None` when it changed one of them or put lines between them.
pub fn follow((a, b): (usize, usize), edit: &[Splice]) -> Option<(usize, usize)> {
    let mut shift = 0;
    for s in edit {
        if s.first > b {
            break;
        }
        if s.last >= a {
            return None;
        }
        shift += s.delta;
    }
    Some((a.checked_add_signed(shift)?, b.checked_add_signed(shift)?))
}

/// [`follow`] for many lines, in order and each on its own, in one pass: a replace_all may have made thousands of
/// splices in a file of many lines.
pub fn follow_all(lines: &mut [Option<usize>], edit: &[Splice]) {
    let (mut next, mut shift) = (edit.iter().peekable(), 0);
    for line in lines {
        let Some(n) = *line else { continue };
        while let Some(s) = next.next_if(|s| s.last < n && s.first <= n) {
            shift += s.delta;
        }
        let changed = next.peek().is_some_and(|s| s.first <= n);
        *line = if changed { None } else { n.checked_add_signed(shift) };
    }
}

/// The lines of `spans` an edit left as they were, where they are after it.
fn carried(spans: &[(usize, usize)], edit: &[Splice]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &(a, b) in spans {
        let (mut at, mut shift) = (a, 0isize);
        for s in edit.iter().take_while(|s| s.first <= b) {
            if s.last >= at {
                if s.first > at {
                    out.push((at.saturating_add_signed(shift), (s.first - 1).saturating_add_signed(shift)));
                }
                at = s.last + 1;
            }
            shift += s.delta;
        }
        if at <= b {
            out.push((at.saturating_add_signed(shift), b.saturating_add_signed(shift)));
        }
    }
    out
}

/// One more showing of a text: joined to what the same read showed of it already, so that a text that comes back again
/// and again (an edit made and undone, one that changes nothing) does not gather them without end.
fn add(shown: &mut Vec<Showing>, s: Showing) {
    match shown.iter_mut().find(|k| (k.read, k.asked) == (s.read, s.asked)) {
        Some(k) => k.spans = joined(k.spans.iter().chain(&s.spans).copied().collect()),
        None => shown.push(s),
    }
}

/// The spans in order, those that meet made one.
fn joined(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        match out.last_mut() {
            Some(m) if a <= m.1.saturating_add(1) => m.1 = m.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Lines `first..=last`, all of them in `spans` (apart or not, in any order).
fn covered(spans: &[(usize, usize)], (first, last): (usize, usize)) -> bool {
    spans.iter().fold(vec![(first, last)], |left, s| left.into_iter().flat_map(|l| without(l, *s)).collect()).is_empty()
}

/// One time lines of a text were put before the model.
#[derive(Debug, Clone)]
struct Showing {
    /// The read it was, the same in every text its lines were carried to.
    read: u64,
    /// The lines its result showed, as they were numbered then: what a cleared read is known by.
    asked: (usize, usize),
    spans: Vec<(usize, usize)>,
}

/// A text a file had.
#[derive(Debug, Clone)]
struct Text {
    tag: String,
    text: Arc<str>,
    shown: Vec<Showing>,
    /// The text our own edit made of it, and how.
    next: Option<(String, Vec<Splice>)>,
    used: u64,
}

#[derive(Debug, Default)]
struct Texts {
    /// Each file's, the one it had last at the end.
    of: HashMap<PathBuf, Vec<Text>>,
    /// Counts tags, reads and uses.
    count: u64,
    /// Where the tags of this session begin, so that one from before a restart is most likely none of these.
    seed: Option<u64>,
    /// The line edits refused of each file, and in whose turn.
    refused: HashMap<PathBuf, (Owner, usize)>,
}

/// The letters and digits of a tag: none that reads as another, the first a letter, so that no tag is a number.
const TAG: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const TAG_FIRST: u64 = 23;

impl Texts {
    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// A tag no text of this session had: a count, its steps spread over all tags.
    fn tag(&mut self) -> String {
        let base = TAG.len() as u64;
        let all = TAG_FIRST * base * base * base;
        let seed = *self.seed.get_or_insert_with(|| std::hash::RandomState::new().build_hasher().finish() % all);
        // 7,919 is prime and divides none of what `all` is made of: every tag comes once before any comes again.
        let mut n = (seed + self.next() % all * 7_919) % all;
        let mut tag = String::with_capacity(4);
        tag.push(TAG[(n % TAG_FIRST) as usize] as char);
        n /= TAG_FIRST;
        for _ in 0..3 {
            tag.push(TAG[(n % base) as usize] as char);
            n /= base;
        }
        tag
    }

    /// The text kept as the file's last one: the same text kept before is that one again.
    fn keep(&mut self, path: &Path, text: &str) -> Option<&mut Text> {
        if text.len() > TEXT_MOST {
            return None;
        }
        let used = self.next();
        let known = self.of.get(path).and_then(|l| l.iter().position(|t| *t.text == *text));
        let last = match known {
            Some(i) => {
                let list = self.of.get_mut(path)?;
                let mut t = list.remove(i);
                if i < list.len() {
                    // An edit was undone: what it made is not what this text is now.
                    t.next = None;
                }
                t.used = used;
                t
            }
            None => Text { tag: self.tag(), text: text.into(), shown: vec![], next: None, used },
        };
        let list = self.of.entry(path.to_path_buf()).or_default();
        list.push(last);
        if list.len() > TEXTS {
            list.remove(0);
        }
        while self.of.values().flatten().map(|t| t.text.len()).sum::<usize>() > TEXTS_BYTES {
            // The one used longest ago goes, never the one just kept.
            let oldest = self.of.iter().flat_map(|(p, l)| l.iter().map(move |t| (t.used, p))).min()?;
            let (at, path) = (oldest.0, oldest.1.clone());
            let list = self.of.get_mut(&path)?;
            list.retain(|t| t.used != at);
            if list.is_empty() {
                self.of.remove(&path);
            }
        }
        self.of.get_mut(path)?.last_mut()
    }

    /// The read that gave lines `span` is no longer before the model: its lines count as shown no more, in any text
    /// they were carried to. Of several reads of the same lines the oldest go, as many as `shown` does not name.
    fn forget(&mut self, path: &Path, span: (usize, usize), shown: &[(usize, usize)]) {
        let Some(list) = self.of.get_mut(path) else { return };
        let mut reads: Vec<u64> =
            list.iter().flat_map(|t| &t.shown).filter(|s| s.read > 0 && s.asked == span).map(|s| s.read).collect();
        reads.sort_unstable();
        reads.dedup();
        let some = !reads.is_empty();
        reads.truncate(reads.len().saturating_sub(shown.iter().filter(|s| **s == span).count()));
        for s in list.iter_mut().flat_map(|t| &mut t.shown) {
            if some {
                if reads.contains(&s.read) {
                    s.spans.clear();
                }
            } else if s.read > 0 && !shown.contains(&s.asked) {
                // Not one read as it was (its result was shortened since): those lines of every read not named.
                s.spans = s.spans.drain(..).flat_map(|p| without(p, span)).collect();
            }
        }
    }
}

/// The lines of the file's text `text` that were shown, by the reads of it that are kept.
fn shown_of(texts: &Texts, path: &Path, text: &str) -> Vec<(usize, usize)> {
    let kept = texts.of.get(path).and_then(|l| l.iter().find(|t| *t.text == *text));
    joined(kept.into_iter().flat_map(|t| &t.shown).flat_map(|s| s.spans.iter().copied()).collect())
}

/// A text an edit by line number refers to, and what of it the model was shown.
#[derive(Debug, Clone)]
pub struct Tagged {
    pub text: Arc<str>,
    spans: Vec<(usize, usize)>,
}

impl Tagged {
    /// Whether the model was shown lines `first..=last`, and still has them.
    pub fn shown(&self, lines: (usize, usize)) -> bool {
        covered(&self.spans, lines)
    }
}

fn print(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

impl ReadStamps {
    fn files(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Seen>> {
        self.files.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lines `first..=last` of the file's `total` were read. Reads of a file as it is add up; one of a file that
    /// changed starts over.
    pub fn read(&self, path: &Path, (first, last): (usize, usize), total: usize) {
        let Some((mtime, len)) = print(path) else { return };
        let mut files = self.files();
        let seen = files.entry(path.to_path_buf()).or_insert(Seen { mtime, len, spans: vec![], all: false, total });
        if (seen.mtime, seen.len) != (mtime, len) {
            *seen = Seen { mtime, len, spans: vec![], all: false, total };
        }
        seen.total = total;
        if total == 0 {
            seen.all = true;
            return;
        }
        seen.spans.push((first, last));
        let merged = joined(std::mem::take(&mut seen.spans));
        seen.all = merged.first().is_some_and(|m| m.0 <= 1 && m.1 >= total);
        seen.spans = merged;
    }

    /// How much of the file has been read, as it is now.
    pub fn status(&self, path: &Path) -> Read {
        let files = self.files();
        let Some(seen) = files.get(path) else { return Read::No };
        if print(path) != Some((seen.mtime, seen.len)) {
            return Read::Changed;
        }
        if seen.all { Read::Whole } else { Read::Part }
    }

    /// The file was written by a tool: `whole` when the model knows all of it now (it wrote all of it, or read all
    /// of it before an edit), else what it had read is no longer a read of the file.
    pub fn wrote(&self, path: &Path, whole: bool) {
        let Some((mtime, len)) = print(path) else { return };
        let mut files = self.files();
        if whole {
            files.insert(path.to_path_buf(), Seen { mtime, len, spans: vec![], all: true, total: usize::MAX });
        } else if let Some(seen) = files.get_mut(path) {
            *seen = Seen { mtime, len, spans: vec![], all: false, total: usize::MAX };
        }
    }

    /// Nothing read is before the model any more (its context was started afresh): every file counts as not read.
    pub fn clear(&self) {
        self.files().clear();
        self.cells().clear();
        let mut t = self.texts();
        t.of.clear();
        t.refused.clear();
    }

    fn cells(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, HashMap<u64, bool>>> {
        self.cells.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The model was shown, or wrote, cells of a notebook with these sources, each whole or only its beginning.
    pub fn knows_cells<'a>(&self, path: &Path, sources: impl IntoIterator<Item = (&'a str, bool)>) {
        let mut cells = self.cells();
        let of = cells.entry(path.to_path_buf()).or_default();
        for (source, whole) in sources {
            *of.entry(hash(source)).or_default() |= whole;
        }
    }

    /// What the model knows of a cell of a notebook as it is now, by its source: all of it (it was shown it whole, or
    /// knows the whole file), a part, or nothing (one changed since it was shown is another cell).
    pub fn cell_known(&self, path: &Path, source: &str) -> Read {
        match self.cells().get(path).and_then(|c| c.get(&hash(source))) {
            Some(true) => Read::Whole,
            _ if self.status(path) == Read::Whole => Read::Whole,
            Some(false) => Read::Part,
            None => Read::No,
        }
    }

    fn texts(&self) -> std::sync::MutexGuard<'_, Texts> {
        self.texts.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The tag of the text a file has now, kept from here on; `None` for one too long to keep.
    pub fn tag(&self, path: &Path, text: &str) -> Option<String> {
        self.texts().keep(path, text).map(|t| t.tag.clone())
    }

    /// A read showed the model lines `asked` of the file's text, but for the lines `cut` (shown in part); its tag.
    pub fn showed(&self, path: &Path, text: &str, asked: (usize, usize), cut: &[usize]) -> Option<String> {
        let mut texts = self.texts();
        let read = texts.next();
        let t = texts.keep(path, text)?;
        let spans = cut.iter().fold(vec![asked], |s, c| s.into_iter().flat_map(|s| without(s, (*c, *c))).collect());
        t.shown.push(Showing { read, asked, spans });
        Some(t.tag.clone())
    }

    /// The text a tag of this file is for, while it is kept.
    pub fn tagged(&self, path: &Path, tag: &str) -> Option<Tagged> {
        let mut texts = self.texts();
        let used = texts.next();
        let t = texts.of.get_mut(path)?.iter_mut().find(|t| t.tag == tag)?;
        t.used = used;
        Some(Tagged { text: t.text.clone(), spans: t.shown.iter().flat_map(|s| s.spans.iter().copied()).collect() })
    }

    /// Our own edits, one after another, that made the file's text of now out of the tagged one; `None` when
    /// something else changed it too.
    pub fn since(&self, path: &Path, tag: &str, now: &str) -> Option<Vec<Vec<Splice>>> {
        let texts = self.texts();
        let list = texts.of.get(path)?;
        let mut at = list.iter().find(|t| t.tag == tag)?;
        let mut edits = Vec::new();
        while *at.text != *now {
            let (next, how) = at.next.as_ref().filter(|_| edits.len() < TEXTS)?;
            edits.push(how.clone());
            at = list.iter().find(|t| t.tag == *next)?;
        }
        Some(edits)
    }

    /// Our own edit made `after` of `before`: the new text's tag. What was shown of the old one is shown of the new
    /// one where the edit left it, and so are the lines the edit gave whole.
    pub fn edited(&self, path: &Path, before: &str, after: &str, edit: &[Splice]) -> Option<String> {
        let mut texts = self.texts();
        let mut shown = Vec::new();
        if let Some(b) = texts.of.get(path).and_then(|l| l.iter().find(|t| *t.text == *before)) {
            shown.extend(b.shown.iter().map(|s| Showing { spans: carried(&s.spans, edit), ..s.clone() }));
        }
        // Looked up once: a replace_all may have thousands of places.
        let known = shown_of(&texts, path, before);
        let mut shift = 0;
        let mut wrote = Vec::new();
        for s in edit {
            let first = s.first.saturating_add_signed(shift);
            let lines = (s.last + 1 - s.first).saturating_add_signed(s.delta);
            if lines > 0 && (s.whole || covered(&known, (s.first, s.last))) {
                wrote.push((first, first + lines - 1));
            }
            shift += s.delta;
        }
        shown.push(Showing { read: 0, asked: (0, 0), spans: joined(wrote) });
        let t = texts.keep(path, after)?;
        let tag = t.tag.clone();
        // A text the file had before: what was shown of it then stays shown.
        shown.into_iter().for_each(|s| add(&mut t.shown, s));
        if before != after
            && let Some(b) = texts.of.get_mut(path).and_then(|l| l.iter_mut().find(|t| *t.text == *before))
        {
            b.next = Some((tag.clone(), edit.to_vec()));
        }
        Some(tag)
    }

    /// An error put these lines of the tagged text before the model.
    pub fn also_showed(&self, path: &Path, tag: &str, spans: Vec<(usize, usize)>) {
        if let Some(t) = self.texts().of.get_mut(path).and_then(|l| l.iter_mut().find(|t| t.tag == tag)) {
            add(&mut t.shown, Showing { read: 0, asked: (0, 0), spans });
        }
    }

    /// Whether the model was shown lines `first..=last` of the file, whose text is `now`, and still has them.
    pub fn has_shown(&self, path: &Path, now: &str, lines: (usize, usize)) -> bool {
        if covered(&shown_of(&self.texts(), path, now), lines) {
            return true;
        }
        let files = self.files();
        files.get(path).is_some_and(|s| {
            print(path) == Some((s.mtime, s.len)) && (s.all && s.spans.is_empty() || covered(&s.spans, lines))
        })
    }

    /// One more line edit of this file refused in this turn: how many that makes.
    pub fn refused(&self, path: &Path, owner: &Owner) -> usize {
        let mut texts = self.texts();
        let r = texts.refused.entry(path.to_path_buf()).or_insert_with(|| (owner.clone(), 0));
        if r.0 != *owner {
            *r = (owner.clone(), 0);
        }
        r.1 += 1;
        r.1
    }

    /// The text of lines `first..=last` is no longer before the model: they count as read no more, but for those of
    /// them that `shown` (other reads still before it) holds. When all of them are shown still, nothing changes.
    pub fn forget(&self, path: &Path, (first, last): (usize, usize), shown: &[(usize, usize)]) {
        self.texts().forget(path, (first, last), shown);
        let mut gone = vec![(first, last)];
        for &(a, b) in shown {
            gone = gone.into_iter().flat_map(|g| without(g, (a, b))).collect();
        }
        let mut files = self.files();
        let Some(seen) = files.get_mut(path) else { return };
        if gone.is_empty() {
            return;
        }
        if seen.all && seen.spans.is_empty() {
            seen.spans = vec![(1, seen.total)];
        }
        for g in gone {
            seen.spans = seen.spans.drain(..).flat_map(|s| without(s, g)).collect();
        }
        seen.all = false;
    }
}

/// The lines of `a..=b` that are not in `from..=to`.
fn without((a, b): (usize, usize), (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    if to < a || from > b {
        return vec![(a, b)];
    }
    let mut left = Vec::new();
    if from > a {
        left.push((a, from - 1));
    }
    if to < b {
        left.push((to + 1, b));
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_add_up_and_a_change_starts_over() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.txt");
        std::fs::write(&p, "1\n2\n3\n4\n").expect("write");
        let s = ReadStamps::default();
        assert_eq!(s.status(&p), Read::No);
        s.read(&p, (1, 2), 4);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (3, 4), 4);
        assert_eq!(s.status(&p), Read::Whole);
        std::fs::write(&p, "1\n2\n3\n4\n5\n").expect("write");
        assert_eq!(s.status(&p), Read::Changed);
        s.read(&p, (2, 5), 5);
        assert_eq!(s.status(&p), Read::Part, "the older read does not count for the new file");
    }

    #[test]
    fn lines_whose_text_is_gone_count_as_read_no_more_unless_another_read_shows_them() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.txt");
        std::fs::write(&p, "1\n2\n3\n4\n").expect("write");
        let s = ReadStamps::default();
        s.read(&p, (1, 4), 4);
        s.forget(&p, (1, 2), &[(1, 4)]);
        assert_eq!(s.status(&p), Read::Whole, "shown still elsewhere");
        s.forget(&p, (2, 3), &[]);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (2, 3), 4);
        assert_eq!(s.status(&p), Read::Whole, "read again, they add up as before");
        // Written whole by the model, then its text gone.
        s.wrote(&p, true);
        s.forget(&p, (1, 1), &[]);
        assert_eq!(s.status(&p), Read::Part);
        // What is left runs to no counted end: a read after it adds to it.
        s.read(&p, (3, 3), 4);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (1, 1), 4);
        assert_eq!(s.status(&p), Read::Whole);
        assert_eq!(without((3, 9), (5, 6)), vec![(3, 4), (7, 9)]);
    }

    #[test]
    fn splices_name_the_lines_an_edit_changed_and_how_far_the_rest_moved() {
        let text = "a\nb\nc\nd";
        let one = |cut: (usize, usize, &str)| {
            let s = splices(text, &[cut]);
            assert_eq!(s.len(), 1);
            (s[0].first, s[0].last, s[0].delta, s[0].whole)
        };
        assert_eq!(one((2, 4, "x\ny\n")), (2, 2, 1, true), "a line by two");
        assert_eq!(one((2, 6, "")), (2, 3, -2, true), "two lines gone");
        assert_eq!(one((2, 2, "x\n")), (2, 1, 1, true), "a line put before the second");
        assert_eq!(one((0, 0, "x\n")), (1, 0, 1, true));
        assert_eq!(one((7, 7, "\nx")), (5, 4, 1, true), "after a last line with no line break");
        assert_eq!(one((6, 7, "x\ny")), (4, 4, 1, true), "that last line by two");
        assert_eq!(one((2, 3, "x")), (2, 2, 0, false), "within a line");
        assert_eq!(one((3, 4, "")), (2, 3, -1, false), "a line break taken out joins two lines");
        assert_eq!(splices("one two\n", &[(0, 3, "1"), (4, 7, "2\n3")]).len(), 1, "two changes in one line");
        let edit = splices(text, &[(0, 0, "x\n"), (4, 6, "")]);
        assert_eq!(follow((2, 2), &edit), Some((3, 3)));
        assert_eq!(follow((3, 3), &edit), None, "it is gone");
        assert_eq!(follow((4, 4), &edit), Some((4, 4)));
        assert_eq!(follow((1, 2), &splices(text, &[(2, 2, "x\n")])), None, "a line was put between them");
        assert_eq!(carried(&[(1, 4)], &edit), [(2, 3), (4, 4)]);
        // Many lines at once, as each alone; and of a big text with a change in every other line.
        for cuts in [vec![], vec![(0, 0, "x\n"), (4, 6, "")], vec![(2, 2, "x\n"), (2, 4, "y\nz\n"), (7, 7, "\nx")]] {
            let edit = splices(text, &cuts);
            let mut all: Vec<Option<usize>> = (1..=4).map(Some).collect();
            follow_all(&mut all, &edit);
            let each: Vec<Option<usize>> = (1..=4).map(|n| follow((n, n), &edit).map(|l| l.0)).collect();
            assert_eq!(all, each, "{cuts:?}");
        }
        let edit: Vec<Splice> =
            (1..=200_000).map(|i| Splice { first: 2 * i, last: 2 * i, delta: 1, whole: true }).collect();
        let mut all: Vec<Option<usize>> = (1..=400_001).map(Some).collect();
        follow_all(&mut all, &edit);
        assert_eq!((all[0], all[1], all[400_000]), (Some(1), None, Some(600_001)));
    }

    #[test]
    fn a_text_that_comes_back_gathers_no_showings() {
        let (s, p) = (ReadStamps::default(), Path::new("/a.txt"));
        let (one, two) = ("a\nb\nc\n", "a\nB\nc\n");
        s.showed(p, one, (1, 3), &[]);
        // An edit that changes nothing, and one made and undone, over and over. Not often: showings that did gather
        // would double each time, and take all of the machine's memory.
        for _ in 0..4 {
            s.edited(p, one, one, &splices(one, &[(2, 4, "b\n")]));
            s.edited(p, one, two, &splices(one, &[(2, 4, "B\n")]));
            s.edited(p, two, one, &splices(two, &[(2, 4, "b\n")]));
        }
        let most = s.texts().of[p].iter().map(|t| t.shown.len()).max();
        assert!(most.is_some_and(|n| n <= 2), "{most:?}");
        assert!(s.has_shown(p, one, (1, 3)) && s.has_shown(p, two, (1, 3)));
        // The read is known still by its lines, and forgotten as it was.
        s.forget(p, (1, 3), &[]);
        assert!(!s.has_shown(p, one, (1, 1)) && s.has_shown(p, one, (2, 2)), "what an edit wrote stays");
    }

    #[test]
    fn a_tag_is_for_one_text_and_our_edits_are_followed() {
        let s = ReadStamps::default();
        let p = Path::new("a.txt");
        let one = s.showed(p, "1\n2\n3\n", (1, 2), &[]).expect("a tag");
        assert_eq!(one.len(), 4);
        assert!(one.as_bytes()[0].is_ascii_lowercase(), "{one}");
        assert_eq!(s.tag(p, "1\n2\n3\n"), Some(one.clone()), "the same text, the same tag");
        let t = s.tagged(p, &one).expect("kept");
        assert!(t.shown((1, 2)) && !t.shown((2, 3)));
        let edit = splices("1\n2\n3\n", &[(0, 2, "x\ny\n")]);
        let two = s.edited(p, "1\n2\n3\n", "x\ny\n2\n3\n", &edit).expect("a tag");
        assert_ne!(one, two);
        let t = s.tagged(p, &two).expect("kept");
        assert!(t.shown((1, 3)) && !t.shown((4, 4)), "what it wrote and what was shown before");
        assert_eq!(s.since(p, &one, "x\ny\n2\n3\n"), Some(vec![edit]));
        assert_eq!(s.since(p, &one, "other"), None);
        assert_eq!(s.since(p, &two, "x\ny\n2\n3\n"), Some(vec![]));
        // The read is cleared: in both texts.
        s.forget(p, (1, 2), &[]);
        assert!(!s.tagged(p, &one).expect("kept").shown((1, 1)));
        assert!(!s.tagged(p, &two).expect("kept").shown((3, 3)) && s.tagged(p, &two).expect("kept").shown((1, 2)));
        // The edit undone: its text is the first again, and nothing is followed to a text the file had since.
        assert_eq!(s.tag(p, "1\n2\n3\n"), Some(one.clone()));
        assert_eq!(s.since(p, &two, "1\n2\n3\n"), None);
        s.clear();
        assert!(s.tagged(p, &one).is_none());
        assert_ne!(s.tag(p, "1\n2\n3\n"), Some(one), "a tag is never given twice");
    }

    #[test]
    fn of_two_reads_of_the_same_lines_the_one_still_there_keeps_them_shown() {
        let s = ReadStamps::default();
        let p = Path::new("a.txt");
        let tag = s.showed(p, "1\n2\n", (1, 2), &[]).expect("a tag");
        s.showed(p, "1\n2\n", (1, 2), &[]);
        s.forget(p, (1, 2), &[(1, 2)]);
        assert!(s.tagged(p, &tag).expect("kept").shown((1, 2)));
        s.forget(p, (1, 2), &[]);
        assert!(!s.tagged(p, &tag).expect("kept").shown((1, 1)));
    }

    #[test]
    fn four_texts_of_a_file_and_32_mb_in_all_are_kept() {
        let s = ReadStamps::default();
        let p = Path::new("a.txt");
        let tags: Vec<String> = (0..5).map(|i| s.tag(p, &format!("{i}\n")).expect("a tag")).collect();
        assert!(s.tagged(p, &tags[0]).is_none() && s.tagged(p, &tags[1]).is_some());
        assert_eq!(s.tag(p, &"x".repeat(TEXT_MOST + 1)), None, "too long to keep");
        let big: Vec<(PathBuf, String)> = (0..9)
            .map(|i| {
                let p = PathBuf::from(format!("{i}.txt"));
                let tag = s.tag(&p, &i.to_string().repeat(TEXT_MOST)).expect("a tag");
                (p, tag)
            })
            .collect();
        assert!(s.tagged(p, &tags[4]).is_none(), "the oldest went");
        assert!(s.tagged(&big[0].0, &big[0].1).is_none() && s.tagged(&big[8].0, &big[8].1).is_some());
        let mut all: Vec<String> = (0..2000).map(|_| s.texts().tag()).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 2000);
    }
}
