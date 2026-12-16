//! A file of any size read by its lines without holding it: where lines start is noted once (every [`STEP`]th line,
//! and the first line after every [`MARK_BYTES`]), in one pass that holds a chunk at a time, and kept for the file as
//! it is (its length, times and inode), so a page anywhere is read from the nearest note, never far from it. A line
//! is kept up to a limit (a page's [`LINE_BYTES`]); the rest of a longer one is passed over, or given in pieces.

use std::borrow::Cow;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Lines between two notes of where a line starts: 16 bytes kept for every 4,096 lines.
const STEP: usize = 4096;
/// Bytes between two notes, at most (the note is at the next line's start): what a page passes over to reach its
/// first line, however long the lines before it are.
pub const MARK_BYTES: u64 = 8 * 1024 * 1024;
/// What is read at once.
const CHUNK: usize = 1 << 20;
/// The most of one line a page keeps: past `LONG_LINE` characters however it is encoded, so a cut line still says it
/// was cut.
pub const LINE_BYTES: usize = 16 * 1024;
/// What one line counts for, at most, toward what a page holds: a line is shown cut at 2,000 characters.
const SHOWN_MOST: usize = 2_100;
/// Files whose notes are kept at once.
const KEPT: usize = 8;
/// Counting a file's lines stops past this (a slow disk, a network one), and says how far it got.
pub const COUNT_TIME: Duration = Duration::from_secs(60);
/// Bytes at a file's end compared when it grew: the same, it was added to and its count goes on from where it was.
const TAIL_SAMPLE: u64 = 4096;
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// What tells a file from itself rewritten: its length, its modification time, and on Unix its change time and
/// inode (a rewrite to the same length within one tick of the clock still changes the change time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    mtime: Option<SystemTime>,
    change: (i64, i64, u64),
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let m = std::fs::metadata(path)?;
    #[cfg(unix)]
    let change = {
        use std::os::unix::fs::MetadataExt;
        (m.ctime(), m.ctime_nsec(), m.ino())
    };
    #[cfg(not(unix))]
    let change = (0, 0, 0);
    Ok(Stamp { len: m.len(), mtime: m.modified().ok(), change })
}

/// Where the lines of one file start, as the file was when they were counted.
#[derive(Debug, Clone)]
pub struct Index {
    stamp: Stamp,
    /// Notes of where a line starts: its number (from 1) and its offset, in order; the first is line 1's.
    marks: Vec<(usize, u64)>,
    /// Its lines, as `split_inclusive('\n')` counts them: a last one without its newline counts.
    pub lines: usize,
    /// Bytes at its start that are not text (a UTF-8 byte-order mark).
    skip: u64,
    /// A NUL byte is in it (past its mark): it is not text.
    pub binary: bool,
    /// The count as it stood at the end, to go on from when the file grows: its newlines, its last byte, a hash of
    /// its last [`TAIL_SAMPLE`] bytes, and the bytes between notes it was counted with.
    newlines: usize,
    last: Option<u8>,
    tail_sum: u64,
    mark_bytes: u64,
}

/// What one read of lines gave: its lines (the first of them line `first`), the most bytes it held at once and the
/// bytes it read (the bounds its tests check).
#[derive(Debug, Default)]
pub struct Page {
    pub lines: Vec<String>,
    pub first: usize,
    pub held: usize,
    pub scanned: u64,
}

static INDEXES: Mutex<Vec<(PathBuf, Arc<Index>)>> = Mutex::new(Vec::new());

fn kept() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Arc<Index>)>> {
    INDEXES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The file's index: the one kept when the file is as it was then, else counted now (from where the kept one ended
/// when the file was only added to), and kept, the oldest of [`KEPT`] let go. Counting stops past [`COUNT_TIME`]
/// with an error of kind `TimedOut`.
pub fn index(path: &Path) -> std::io::Result<Arc<Index>> {
    index_with(path, Instant::now() + COUNT_TIME, MARK_BYTES)
}

/// [`index`] counting until `until`, with a note every `mark_bytes` bytes at most.
pub fn index_with(path: &Path, until: Instant, mark_bytes: u64) -> std::io::Result<Arc<Index>> {
    let now = stamp(path)?;
    let older = {
        let mut kept = kept();
        match kept.iter().position(|(p, _)| p == path) {
            Some(at) => {
                let found = kept.remove(at);
                if found.1.stamp == now && found.1.mark_bytes == mark_bytes {
                    let i = found.1.clone();
                    kept.push(found);
                    return Ok(i);
                }
                Some(found.1)
            }
            None => None,
        }
    };
    let grown = older.filter(|o| o.mark_bytes == mark_bytes && now.len > o.stamp.len && same_tail(path, o));
    let i = Arc::new(count(path, now, grown.as_deref(), until, mark_bytes)?);
    let mut kept = kept();
    kept.retain(|(p, _)| p != path);
    if kept.len() >= KEPT {
        kept.remove(0);
    }
    kept.push((path.to_path_buf(), i.clone()));
    Ok(i)
}

/// Lets go of the file's index (its notes were found not to fit the file).
fn forget(path: &Path) {
    kept().retain(|(p, _)| p != path);
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The hash of the [`TAIL_SAMPLE`] bytes before `end`.
fn tail_sum(f: &mut std::fs::File, end: u64) -> std::io::Result<u64> {
    let from = end.saturating_sub(TAIL_SAMPLE);
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::new();
    f.take(end - from).read_to_end(&mut buf)?;
    Ok(fnv(&buf))
}

/// Whether the file still holds, where the index's count ended, what it held then: it was added to, not rewritten.
fn same_tail(path: &Path, old: &Index) -> bool {
    std::fs::File::open(path).and_then(|mut f| tail_sum(&mut f, old.stamp.len)).is_ok_and(|s| s == old.tail_sum)
}

fn count(path: &Path, stamp: Stamp, from: Option<&Index>, until: Instant, mark_bytes: u64) -> std::io::Result<Index> {
    let mut f = std::fs::File::open(path)?;
    let mut ix = match from {
        Some(old) => Index { stamp, ..old.clone() },
        None => Index {
            stamp,
            marks: vec![(1, 0)],
            lines: 0,
            skip: 0,
            binary: false,
            newlines: 0,
            last: None,
            tail_sum: 0,
            mark_bytes,
        },
    };
    let mut at = from.map_or(0, |o| o.stamp.len);
    f.seek(SeekFrom::Start(at))?;
    // Only what the file held when it was stamped: what is added while it is counted waits for the next count.
    let mut r = (&mut f).take(stamp.len - at);
    let mut buf = vec![0u8; CHUNK];
    loop {
        if Instant::now() >= until {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "counting its lines stopped after {} s, {} of {} MB read",
                    COUNT_TIME.as_secs(),
                    at / (1024 * 1024),
                    stamp.len.div_ceil(1024 * 1024)
                ),
            ));
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        let mut body = chunk;
        if at == 0 && chunk.starts_with(&BOM) {
            ix.skip = 3;
            ix.marks[0] = (1, 3);
            body = &chunk[3..];
        }
        ix.binary |= memchr::memchr(0, body).is_some();
        for i in memchr::memchr_iter(b'\n', chunk) {
            ix.newlines += 1;
            let next = at + i as u64 + 1;
            let since = next - ix.marks.last().map_or(0, |m| m.1);
            if ix.newlines.is_multiple_of(STEP) || since >= mark_bytes {
                ix.marks.push((ix.newlines + 1, next));
            }
        }
        ix.last = Some(chunk[n - 1]);
        at += n as u64;
    }
    ix.lines = ix.newlines + usize::from(ix.last.is_some_and(|b| b != b'\n') && at > ix.skip);
    ix.tail_sum = tail_sum(&mut f, at)?;
    Ok(ix)
}

/// Bytes `buf` ends with that begin a character they do not finish (a cut through it).
fn split_char(buf: &[u8]) -> usize {
    let len = buf.len();
    for back in 1..=len.min(4) {
        let b = buf[len - back];
        if b & 0xC0 != 0x80 {
            let need = match b {
                0xF0..=0xFF => 4,
                0xE0..=0xEF => 3,
                0xC0..=0xDF => 2,
                _ => 1,
            };
            return if need > back { back } else { 0 };
        }
    }
    0
}

/// A file read a line at a time, each kept up to `cap` bytes: the rest passed over (or, given `pieces`, each line in
/// pieces of `cap` bytes at most, cut between characters), with a check to stop at between reads.
pub struct Lines<'a> {
    r: BufReader<std::fs::File>,
    buf: Vec<u8>,
    carry: Vec<u8>,
    cap: usize,
    pieces: bool,
    /// The notes of the file's index, to go past the rest of a long line without reading it.
    marks: Option<&'a [(usize, u64)]>,
    /// The number of the line last given (in pieces: the one being given).
    pub n: usize,
    /// Where the next byte read is, from the file's start, and the bytes read (not gone past by a note).
    pub at: u64,
    pub read: u64,
    /// The line last given was longer than it holds (in pieces: never).
    pub cut: bool,
    /// The quotes (`"`) in the part of a cut line passed over (what a CSV record's end hangs on), when not gone past
    /// by a note.
    pub rest_quotes: usize,
    /// The piece last given starts its line, and the one last given ends it.
    pub starts: bool,
    pub ends: bool,
    /// The check said to stop before the file's end.
    pub stopped: bool,
}

impl<'a> Lines<'a> {
    /// The file read from its first line (past a byte-order mark), each line kept up to `cap` bytes.
    pub fn open(path: &Path, cap: usize, pieces: bool) -> std::io::Result<Lines<'a>> {
        let mut f = std::fs::File::open(path)?;
        let mut head = [0u8; 3];
        let mut got = 0;
        while got < 3 {
            let n = f.read(&mut head[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        let skip = if head[..got] == BOM { 3 } else { 0 };
        f.seek(SeekFrom::Start(skip))?;
        Ok(Lines::of(f, cap, pieces, None, 0, skip))
    }

    /// The file read from the note nearest before line `first`, by its index (the lines before `first` still given).
    /// None when the note does not fall at a line's start: the file is not as it was counted.
    pub fn from(path: &Path, idx: &'a Index, first: usize, cap: usize) -> std::io::Result<Option<Lines<'a>>> {
        let mut f = std::fs::File::open(path)?;
        let at = idx.marks.partition_point(|m| m.0 <= first.max(1)).saturating_sub(1);
        let (line, offset) = idx.marks[at];
        if offset > idx.skip {
            let mut before = [0u8; 1];
            f.seek(SeekFrom::Start(offset - 1))?;
            if f.read(&mut before)? != 1 || before[0] != b'\n' {
                return Ok(None);
            }
        }
        f.seek(SeekFrom::Start(offset))?;
        Ok(Some(Lines::of(f, cap, false, Some(&idx.marks), line - 1, offset)))
    }

    fn of(f: std::fs::File, cap: usize, pieces: bool, marks: Option<&'a [(usize, u64)]>, n: usize, at: u64) -> Self {
        Lines {
            r: BufReader::with_capacity(64 * 1024, f),
            buf: Vec::new(),
            carry: Vec::new(),
            cap,
            pieces,
            marks,
            n,
            at,
            read: 0,
            cut: false,
            rest_quotes: 0,
            starts: true,
            ends: true,
            stopped: false,
        }
    }

    /// The bytes of the line (or piece) last given, its newline left off.
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }

    /// Those bytes as text (bytes that are not UTF-8 shown as �).
    pub fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.buf)
    }

    /// The bytes it holds at once.
    pub fn held(&self) -> usize {
        self.buf.capacity() + self.carry.capacity() + self.r.capacity()
    }

    /// Reads the next line (or piece); false at the end of the file, or when `stop`, asked with where the read is
    /// before each read, says to stop (then `stopped`).
    pub fn next(&mut self, stop: &mut dyn FnMut(u64) -> bool) -> std::io::Result<bool> {
        self.buf.clear();
        self.starts = self.ends;
        if self.starts {
            self.cut = false;
            self.rest_quotes = 0;
        }
        self.buf.append(&mut self.carry);
        let mut any = !self.buf.is_empty();
        loop {
            if stop(self.at) {
                self.stopped = true;
                return Ok(false);
            }
            let avail = self.r.fill_buf()?;
            if avail.is_empty() {
                // The end of the file: a last line without its newline, or the end of one given in pieces.
                if !any && self.starts {
                    return Ok(false);
                }
                self.end_line();
                return Ok(true);
            }
            any = true;
            let (take, done) = match memchr::memchr(b'\n', avail) {
                Some(i) => (i, true),
                None => (avail.len(), false),
            };
            // Once cut, nothing more of the line is kept (its end was cut back to a character's start).
            let room = if self.cut { 0 } else { self.cap.saturating_sub(self.buf.len()) };
            let keep = take.min(room);
            self.buf.extend_from_slice(&avail[..keep]);
            if keep < take {
                if self.pieces {
                    // A piece is full: what it ends with of a character goes on to the next one.
                    self.r.consume(keep);
                    self.at += keep as u64;
                    self.read += keep as u64;
                    let split = split_char(&self.buf);
                    self.carry.extend_from_slice(&self.buf[self.buf.len() - split..]);
                    self.buf.truncate(self.buf.len() - split);
                    if self.starts {
                        self.n += 1;
                    }
                    self.ends = false;
                    return Ok(true);
                }
                if !self.cut {
                    self.cut = true;
                    let split = split_char(&self.buf);
                    self.buf.truncate(self.buf.len() - split);
                    // A note at the next line: go there, past the rest of this one, without reading it.
                    let line = self.n + 1;
                    let after = self.marks.and_then(|m| m.get(m.partition_point(|x| x.0 <= line)).copied());
                    if let Some((_, offset)) = after.filter(|x| x.0 == line + 1) {
                        self.read += keep as u64;
                        self.r.seek(SeekFrom::Start(offset))?;
                        self.at = offset;
                        self.end_line();
                        return Ok(true);
                    }
                }
                self.rest_quotes += memchr::memchr_iter(b'"', &avail[keep..take]).count();
            }
            self.r.consume(take + usize::from(done));
            self.at += (take + usize::from(done)) as u64;
            self.read += (take + usize::from(done)) as u64;
            if done {
                self.end_line();
                return Ok(true);
            }
        }
    }

    fn end_line(&mut self) {
        if self.starts {
            self.n += 1;
        }
        self.ends = true;
    }
}

/// What a line counts for toward what a page holds: its characters, as a read shows them (cut), and its number.
fn cost(text: &str) -> usize {
    text.chars().count().min(SHOWN_MOST) + 8
}

/// Lines `first..=end` (from 1) of the file, as text (bytes that are not UTF-8 shown as �), until they hold `most`
/// characters past which no more are needed (one line past it is kept, so a caller sees the page did not fit). An
/// empty page when the file is not as its index says (the index is let go, so a read again counts it anew).
pub fn page(path: &Path, idx: &Index, (first, end): (usize, usize), most: usize) -> std::io::Result<Page> {
    read_page(path, idx, (first, end), most, false)
}

/// The last lines of `first..=end` that fit in `most` characters (at least one): what a read of a file's end shows.
pub fn page_end(path: &Path, idx: &Index, (first, end): (usize, usize), most: usize) -> std::io::Result<Page> {
    read_page(path, idx, (first, end), most, true)
}

fn read_page(
    path: &Path,
    idx: &Index,
    (first, end): (usize, usize),
    most: usize,
    end_first: bool,
) -> std::io::Result<Page> {
    let mut page = Page { first, ..Page::default() };
    if first == 0 || first > end || first > idx.lines {
        return Ok(page);
    }
    let Some(mut l) = Lines::from(path, idx, first, LINE_BYTES)? else {
        forget(path);
        return Ok(page);
    };
    let mut kept = std::collections::VecDeque::new();
    let (mut chars, mut kept_bytes) = (0, 0);
    while l.n < end.min(idx.lines) {
        if !l.next(&mut |_| false)? {
            break;
        }
        if l.n < first {
            continue;
        }
        let text = l.text().into_owned();
        chars += cost(&text);
        kept_bytes += text.len();
        kept.push_back(text);
        if end_first {
            while chars > most && kept.len() > 1 {
                let gone: String = kept.pop_front().unwrap_or_default();
                chars -= cost(&gone);
                kept_bytes -= gone.len();
                page.first += 1;
            }
        }
        page.held = page.held.max(kept_bytes + l.held());
        if !end_first && chars > most {
            break;
        }
    }
    page.scanned = l.read;
    page.lines = kept.into();
    Ok(page)
}

/// Each line of the file in turn (from line 1, each cut as [`page`] cuts it), given with its number to `each` until
/// it says to stop; the most bytes held at once.
pub fn each_line(path: &Path, mut each: impl FnMut(usize, &str) -> bool) -> std::io::Result<usize> {
    let mut l = Lines::open(path, LINE_BYTES, false)?;
    let mut held = 0;
    while l.next(&mut |_| false)? {
        held = held.max(l.held());
        if !each(l.n, &l.text()) {
            break;
        }
    }
    Ok(held)
}

/// Whether the file's start looks like text this reads in pages: no NUL in its first 8 KiB, and no UTF-16 or UTF-32
/// byte-order mark (those are read whole, up to a size). A NUL further on is found by the count ([`Index::binary`]).
pub fn sniff(path: &Path) -> std::io::Result<Sniff> {
    let mut f = std::fs::File::open(path)?;
    let mut head = vec![0u8; 8192];
    let mut got = 0;
    while got < head.len() {
        let n = f.read(&mut head[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let head = &head[..got];
    Ok(match head {
        [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] | [0, 0, 0xFE, 0xFF, ..] => Sniff::Wide,
        _ if head.contains(&0) => Sniff::Binary,
        _ => Sniff::Text,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    Text,
    /// UTF-16 or UTF-32, by its mark.
    Wide,
    Binary,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(text: &str) -> Vec<&str> {
        text.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect()
    }

    #[test]
    fn counts_and_pages_as_a_whole_read_does() {
        let d = tempfile::tempdir().expect("temp");
        let cases = [
            "".to_string(),
            "one".into(),
            "one\n".into(),
            "a\r\nb\r\n".into(),
            "\u{feff}first\nsecond".into(),
            (1..=10_000).map(|i| format!("line {i}\n")).collect(),
            (1..=9_000).map(|i| format!("é{i}")).collect::<Vec<_>>().join("\n"),
        ];
        for (k, text) in cases.iter().enumerate() {
            let p = d.path().join(format!("f{k}"));
            std::fs::write(&p, text).expect("write");
            let idx = index(&p).expect("index");
            let body = text.strip_prefix('\u{feff}').unwrap_or(text);
            let want = lines_of(body);
            assert_eq!(idx.lines, want.len(), "case {k}");
            for (first, end) in [(1, 3), (4095, 4098), (4096, 4096), (8191, 8200), (9_999, 10_000)] {
                if first > want.len() {
                    continue;
                }
                let got = page(&p, &idx, (first, end), usize::MAX).expect("page");
                let end = end.min(want.len());
                assert_eq!(got.lines, want[first - 1..end], "case {k} {first}-{end}");
            }
        }
    }

    #[test]
    fn a_changed_file_is_counted_again() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("log");
        std::fs::write(&p, "a\nb\n").expect("write");
        assert_eq!(index(&p).expect("index").lines, 2);
        std::fs::write(&p, "a\nb\nc\n").expect("write");
        assert_eq!(index(&p).expect("index").lines, 3);
    }

    #[test]
    fn a_page_stops_past_what_it_may_hold_and_a_long_line_is_kept_in_part() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("f");
        let long = "x".repeat(LINE_BYTES * 4);
        std::fs::write(&p, format!("a\n{long}\nb\n")).expect("write");
        let idx = index(&p).expect("index");
        assert_eq!(idx.lines, 3);
        let got = page(&p, &idx, (1, 3), usize::MAX).expect("page");
        assert_eq!(got.lines.len(), 3);
        assert_eq!(got.lines[1].len(), LINE_BYTES);
        assert_eq!(got.lines[2], "b");
        let got = page(&p, &idx, (1, 3), 5).expect("page");
        assert_eq!(got.lines.len(), 1, "one line is past five characters");
        assert_eq!(sniff(&p).expect("sniff"), Sniff::Text);
        std::fs::write(&p, b"a\0b").expect("write");
        assert_eq!(sniff(&p).expect("sniff"), Sniff::Binary);
        std::fs::write(&p, b"\xff\xfea\0").expect("write");
        assert_eq!(sniff(&p).expect("sniff"), Sniff::Wide);
    }

    #[test]
    fn a_long_line_mid_page_a_byte_not_utf8_and_a_cut_through_a_character() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("f");
        // "a", then é (2 bytes) after it: the cut at LINE_BYTES falls inside one.
        let split = format!("a{}", "é".repeat(LINE_BYTES));
        let mut bytes = format!("one\n{}\n{split}\n", "x".repeat(LINE_BYTES * 3)).into_bytes();
        bytes.extend_from_slice(b"b\xffc\nlast\n");
        std::fs::write(&p, &bytes).expect("write");
        let idx = index(&p).expect("index");
        assert_eq!(idx.lines, 5);
        let got = page(&p, &idx, (1, 5), usize::MAX).expect("page");
        assert_eq!(got.lines.len(), 5);
        assert_eq!(got.lines[0], "one");
        assert_eq!(got.lines[1], "x".repeat(LINE_BYTES));
        assert!(!got.lines[2].contains('\u{fffd}'), "a cut keeps whole characters");
        assert_eq!(got.lines[2].len(), LINE_BYTES - 1, "the é the cut went through left out");
        assert_eq!(got.lines[3], "b\u{fffd}c");
        assert_eq!(got.lines[4], "last");
    }

    /// By the change time and inode, which only Unix gives here.
    #[cfg(unix)]
    #[test]
    fn a_file_rewritten_to_its_length_and_time_is_counted_again() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("log");
        let old: String = (0..10_000).map(|i| format!("{:<9}\n", i % 10)).collect();
        std::fs::write(&p, &old).expect("write");
        let when = std::fs::metadata(&p).expect("meta").modified().expect("mtime");
        let first = index(&p).expect("index");
        assert_eq!(first.lines, 10_000);
        // The same bytes, lines of another length: the old notes would start pages inside lines.
        let new: String = (0..20_000).map(|i| format!("{:<4}\n", i % 10)).collect();
        assert_eq!(new.len(), old.len());
        // Past the clock's tick (a file's times move by a few ms at a time): within one, only the notes' check is left.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(&p, &new).expect("write");
        std::fs::File::options().write(true).open(&p).expect("open").set_modified(when).expect("time");
        let idx = index(&p).expect("index");
        assert_eq!(idx.lines, 20_000);
        assert_eq!(page(&p, &idx, (5000, 5001), usize::MAX).expect("page").lines, ["9   ", "0   "]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_is_read_as_the_file() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("real.log");
        std::fs::write(&p, "a\nb\nc\n").expect("write");
        let link = d.path().join("link.log");
        std::os::unix::fs::symlink(&p, &link).expect("link");
        let idx = index(&link).expect("index");
        assert_eq!(page(&link, &idx, (2, 3), usize::MAX).expect("page").lines, ["b", "c"]);
    }

    #[test]
    fn a_page_after_long_lines_reads_from_a_note_near_it_not_through_them() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("f");
        // 40 lines of 256 KiB, then short ones: notes every 1 MiB here (8 MiB in use).
        let mut text: String = (0..40).map(|i| format!("{i}{}\n", "x".repeat(256 * 1024))).collect();
        text.push_str(&(1..=10).map(|i| format!("end {i}\n")).collect::<String>());
        std::fs::write(&p, &text).expect("write");
        let idx = index_with(&p, Instant::now() + COUNT_TIME, 1024 * 1024).expect("index");
        assert_eq!(idx.lines, 50);
        let got = page(&p, &idx, (45, 46), usize::MAX).expect("page");
        assert_eq!(got.lines, ["end 5", "end 6"]);
        assert!(got.scanned <= 2 * 1024 * 1024, "{}", got.scanned);
        // A page of one long line goes past its rest to the next line by its note.
        let p2 = d.path().join("g");
        std::fs::write(&p2, format!("a\n{}\nb\n", "y".repeat(5 * 1024 * 1024))).expect("write");
        let idx = index_with(&p2, Instant::now() + COUNT_TIME, 1024 * 1024).expect("index");
        let got = page(&p2, &idx, (2, 3), usize::MAX).expect("page");
        assert_eq!(got.lines, ["y".repeat(LINE_BYTES), "b".to_string()]);
        assert!(got.scanned < 1024 * 1024, "{}", got.scanned);
        // The end of a page: the last lines that fit.
        let got = page_end(&p, &index(&p).expect("index"), (41, 50), 40).expect("page");
        assert_eq!((got.first, got.lines.len()), (48, 3), "{:?}", got.lines);
    }

    #[test]
    fn a_file_added_to_is_counted_on_from_where_it_was_and_a_count_past_its_time_stops() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("grows.log");
        std::fs::write(&p, "a\nb").expect("write");
        assert_eq!(index(&p).expect("index").lines, 2);
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&p).expect("open").write_all(b"c\nd\n").expect("add");
        let idx = index(&p).expect("index");
        assert_eq!(idx.lines, 3);
        assert_eq!(page(&p, &idx, (1, 3), usize::MAX).expect("page").lines, ["a", "bc", "d"]);
        // Rewritten longer, not added to: counted anew.
        std::fs::write(&p, "x\ny\nz\nw\nv\n").expect("write");
        assert_eq!(index(&p).expect("index").lines, 5);
        let e = index_with(&d.path().join("grows.log"), Instant::now(), MARK_BYTES);
        assert!(e.is_ok(), "a file as it was kept is not counted again");
        std::fs::write(&p, "new\n").expect("write");
        let e = index_with(&p, Instant::now(), MARK_BYTES).expect_err("no time to count");
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(e.to_string().starts_with("counting its lines stopped after 60 s, 0 of 1 MB read"), "{e}");
    }

    #[test]
    fn a_nul_anywhere_past_its_mark_is_found_by_the_count() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("f");
        let mut bytes = "text\n".repeat(10_000).into_bytes();
        std::fs::write(&p, &bytes).expect("write");
        assert!(!index(&p).expect("index").binary);
        bytes.push(0);
        std::fs::write(&p, &bytes).expect("write");
        assert!(index(&p).expect("index").binary);
    }
}
