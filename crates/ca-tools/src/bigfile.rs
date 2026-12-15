//! A file of any size read by its lines without holding it: where every [`STEP`]th line starts is noted once, in
//! one pass that holds a chunk at a time, and kept for the file as it is (its length and time), so a page anywhere
//! is read from the nearest note. A line holds [`LINE_BYTES`] at most; the rest of a longer one is passed over.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Lines between two notes of where a line starts: 8 bytes kept for every 4,096 lines.
const STEP: usize = 4096;
/// What is read at once.
const CHUNK: usize = 1 << 20;
/// The most of one line that is kept: past `LONG_LINE` characters however it is encoded, so a cut line still says it
/// was cut.
pub const LINE_BYTES: usize = 16 * 1024;
/// What one line counts for, at most, toward what a page holds: a line is shown cut at 2,000 characters.
const SHOWN_MOST: usize = 2_100;
/// Files whose notes are kept at once.
const KEPT: usize = 8;

/// Where the lines of one file start, as the file was when they were counted.
#[derive(Debug)]
pub struct Index {
    len: u64,
    mtime: Option<SystemTime>,
    /// Where line `1 + k * STEP` starts, for each k.
    marks: Vec<u64>,
    /// Its lines, as `split_inclusive('\n')` counts them: a last one without its newline counts.
    pub lines: usize,
    /// Bytes at its start that are not text (a UTF-8 byte-order mark).
    skip: u64,
}

/// What one read of lines gave, and the most bytes it held at once (the bound its tests check).
#[derive(Debug, Default)]
pub struct Page {
    pub lines: Vec<String>,
    pub held: usize,
}

fn stamp(path: &Path) -> std::io::Result<(u64, Option<SystemTime>)> {
    let m = std::fs::metadata(path)?;
    Ok((m.len(), m.modified().ok()))
}

static INDEXES: Mutex<Vec<(PathBuf, Arc<Index>)>> = Mutex::new(Vec::new());

/// The file's index: the one kept when the file is as it was then, else counted now (and kept, the oldest of
/// [`KEPT`] let go).
pub fn index(path: &Path) -> std::io::Result<Arc<Index>> {
    let (len, mtime) = stamp(path)?;
    {
        let mut kept = INDEXES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(at) = kept.iter().position(|(p, i)| p == path && i.len == len && i.mtime == mtime) {
            let found = kept.remove(at);
            let i = found.1.clone();
            kept.push(found);
            return Ok(i);
        }
    }
    let i = Arc::new(count(path, len, mtime)?);
    let mut kept = INDEXES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    kept.retain(|(p, _)| p != path);
    if kept.len() >= KEPT {
        kept.remove(0);
    }
    kept.push((path.to_path_buf(), i.clone()));
    Ok(i)
}

fn count(path: &Path, len: u64, mtime: Option<SystemTime>) -> std::io::Result<Index> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; CHUNK];
    let mut marks = vec![0u64];
    let (mut at, mut newlines, mut last) = (0u64, 0usize, None);
    let mut skip = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if at == 0 && buf[..n].starts_with(&[0xEF, 0xBB, 0xBF]) {
            skip = 3;
            marks[0] = 3;
        }
        for i in memchr::memchr_iter(b'\n', &buf[..n]) {
            newlines += 1;
            if newlines % STEP == 0 {
                marks.push(at + i as u64 + 1);
            }
        }
        last = Some(buf[n - 1]);
        at += n as u64;
    }
    let lines = newlines + usize::from(last.is_some_and(|b| b != b'\n') && at > skip);
    Ok(Index { len, mtime, marks, lines, skip })
}

/// Reads one line from `r` into `line` (its newline left off), keeping [`LINE_BYTES`] of it at most and passing
/// over the rest; false at the end of the file.
fn next_line(r: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    line.clear();
    let mut any = false;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Ok(any);
        }
        any = true;
        let (take, done) = match memchr::memchr(b'\n', buf) {
            Some(i) => (i, true),
            None => (buf.len(), false),
        };
        let room = LINE_BYTES.saturating_sub(line.len());
        line.extend_from_slice(&buf[..take.min(room)]);
        r.consume(take + usize::from(done));
        if done {
            return Ok(true);
        }
    }
}

/// Lines `first..=end` (from 1) of the file, as text (bytes that are not UTF-8 shown as �), until they hold `most`
/// characters past which no more are needed (one line past it is kept, so a caller sees the page did not fit).
pub fn page(path: &Path, idx: &Index, (first, end): (usize, usize), most: usize) -> std::io::Result<Page> {
    let mut page = Page::default();
    if first == 0 || first > end || first > idx.lines {
        return Ok(page);
    }
    let mut f = std::fs::File::open(path)?;
    let mark = (first - 1) / STEP;
    f.seek(SeekFrom::Start(idx.marks.get(mark).copied().unwrap_or(idx.skip)))?;
    let mut r = BufReader::with_capacity(64 * 1024, f);
    let mut line = Vec::new();
    let mut n = mark * STEP;
    let mut chars = 0;
    let mut kept_bytes = 0;
    while n < end.min(idx.lines) {
        if !next_line(&mut r, &mut line)? {
            break;
        }
        n += 1;
        if n < first {
            continue;
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        chars += text.chars().count().min(SHOWN_MOST) + 8;
        kept_bytes += text.len();
        page.held = page.held.max(kept_bytes + line.capacity() + r.capacity());
        page.lines.push(text);
        if chars > most {
            break;
        }
    }
    Ok(page)
}

/// Each line of the file in turn (from line 1, each cut as [`page`] cuts it), given with its number to `each` until
/// it says to stop; the most bytes held at once.
pub fn each_line(path: &Path, mut each: impl FnMut(usize, &str) -> bool) -> std::io::Result<usize> {
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 3];
    let n = f.read(&mut head)?;
    f.seek(SeekFrom::Start(if head[..n] == [0xEF, 0xBB, 0xBF] { 3 } else { 0 }))?;
    let mut r = BufReader::with_capacity(64 * 1024, f);
    let mut line = Vec::new();
    let mut held = 0;
    let mut number = 0;
    while next_line(&mut r, &mut line)? {
        number += 1;
        let text = String::from_utf8_lossy(&line);
        held = held.max(line.capacity() + r.capacity());
        if !each(number, &text) {
            break;
        }
    }
    Ok(held)
}

/// Whether the file's start looks like text this reads in pages: no NUL in its first 8 KiB, and no UTF-16 or UTF-32
/// byte-order mark (those are read whole, up to a size).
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
}
