//! A model reading the same lines of a file again and again with nothing written between. In a small window the
//! older reads are cleared as the new ones come in, so a file bigger than the window cannot be held: a model that
//! reads it through, then reads it through again to find what it let go, goes round for hours and writes nothing.
//! This watches the files' lines a turn has read since it last changed something, and tells the model, in a note,
//! where to put what it takes from a file so that it need not read it again. It never ends the turn: the note is
//! all it does, at most [`MOST_NOTES`] times in a turn, each stronger than the one before. A turn makes a watch and
//! drops it.

use std::collections::HashMap;
use std::path::PathBuf;

/// Lines of a file read again (most of them read already since the last change) this many times make a note.
const AGAIN: usize = 3;
/// Notes a turn is given at most.
const MOST_NOTES: usize = 4;

/// The lines of a file, first to last (from 1).
pub type Span = (usize, usize);

/// A file's lines a step read: the file as the workspace names it, as the model named it, and the lines.
pub type Read = (PathBuf, String, Span);

#[derive(Debug, Default)]
pub struct SweepWatch {
    /// What each file's lines read since the last change are, as sorted spans that do not touch.
    seen: HashMap<PathBuf, Vec<Span>>,
    /// Reads of lines mostly seen already, per file, since its last note.
    again: HashMap<PathBuf, usize>,
    notes: usize,
}

/// What a note says of: the file and how many times its lines were read again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sweep {
    pub file: String,
    pub times: usize,
    /// 1 for the first note of the turn, up.
    pub level: usize,
}

impl Sweep {
    /// What the model reads of it.
    pub fn note(&self) -> String {
        let (file, times) = (&self.file, self.times);
        match self.level {
            1 => format!(
                "(Code Arena: you have read lines of {file} again {times} times since you last changed anything, and older reads are cleared as new ones come in, so reading it through again does not keep it. Put what you take from it where it stays: write the code for the part you have just read now, or save what you need (names, exact messages, values) in a notes file, and read that file instead. Then read on.)"
            ),
            2 => format!(
                "(Code Arena: you are still reading {file} again and again ({times} more times) and nothing has been written. The window cannot hold it all. Take one part, write the code or the notes for that part at once, then the next part. Do not read ahead of what you have written.)"
            ),
            _ => format!(
                "(Code Arena: {file} has been read again {times} more times with nothing written. Write now: the code for what you have read, or a notes file of what you need from it. If something blocks you, say what.)"
            ),
        }
    }

    /// What the person is told.
    pub fn notice(&self) -> String {
        format!(
            "The model keeps reading {} again with nothing written ({} more times): it is told to write what it needs from it, then read on.",
            self.file, self.times
        )
    }
}

impl SweepWatch {
    /// A step ended: the lines of files it read (each file as the workspace names it, with the name to show), and
    /// whether it changed something (a file written, a command run), which makes what was read before no longer
    /// what is there. Gives a note when a file's lines have been read again often enough, if one is due.
    pub fn step(&mut self, reads: &[Read], changed: bool) -> Option<Sweep> {
        if changed {
            self.seen.clear();
            self.again.clear();
        }
        let mut found = None;
        for (path, shown, span) in reads {
            let spans = self.seen.entry(path.clone()).or_default();
            let width = span.1.saturating_sub(span.0) + 1;
            let before = covered(spans, *span);
            add(spans, *span);
            if before * 2 < width {
                continue;
            }
            let n = self.again.entry(path.clone()).or_default();
            *n += 1;
            if *n >= AGAIN && self.notes < MOST_NOTES && found.is_none() {
                self.notes += 1;
                found = Some(Sweep { file: shown.clone(), times: *n, level: self.notes });
                *n = 0;
            }
        }
        found
    }
}

/// How many of the lines of `span` the sorted `spans` hold.
fn covered(spans: &[Span], span: Span) -> usize {
    spans
        .iter()
        .map(|&(a, b)| {
            let (lo, hi) = (a.max(span.0), b.min(span.1));
            if lo <= hi { hi - lo + 1 } else { 0 }
        })
        .sum()
}

/// `span` put in `spans`, joined with those it touches.
fn add(spans: &mut Vec<Span>, span: Span) {
    spans.push(span);
    spans.sort_unstable();
    let mut joined: Vec<Span> = Vec::with_capacity(spans.len());
    for &(a, b) in spans.iter() {
        match joined.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    *spans = joined;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(file: &str, a: usize, b: usize) -> Vec<Read> {
        vec![(PathBuf::from(format!("/w/{file}")), file.to_string(), (a, b))]
    }

    #[test]
    fn spans_join_and_count_what_they_cover() {
        let mut s = vec![];
        add(&mut s, (1, 10));
        add(&mut s, (30, 40));
        add(&mut s, (11, 20));
        assert_eq!(s, vec![(1, 20), (30, 40)]);
        assert_eq!(covered(&s, (15, 35)), 6 + 6);
        assert_eq!(covered(&s, (21, 29)), 0);
    }

    #[test]
    fn a_file_read_through_once_is_no_note_however_long() {
        let mut w = SweepWatch::default();
        for i in 0..40 {
            assert!(w.step(&read("v.py", i * 200 + 1, i * 200 + 200), false).is_none(), "{i}");
        }
    }

    #[test]
    fn the_same_lines_read_again_three_times_is_a_note_and_it_says_where_the_file_is() {
        let mut w = SweepWatch::default();
        assert!(w.step(&read("v.py", 1, 200), false).is_none());
        assert!(w.step(&read("v.py", 1, 200), false).is_none(), "the first time again");
        assert!(w.step(&read("v.py", 1, 200), false).is_none(), "the second");
        let s = w.step(&read("v.py", 1, 200), false).expect("the third");
        assert_eq!((s.file.as_str(), s.times, s.level), ("v.py", 3, 1));
        assert!(s.note().contains("write the code") && s.note().contains("notes file"), "{}", s.note());
    }

    #[test]
    fn a_sweep_a_second_time_is_noted_a_few_pages_in_and_again_only_after_three_more() {
        let mut w = SweepWatch::default();
        let mut notes = vec![];
        for round in 0..2 {
            for i in 0..6 {
                notes.extend(w.step(&read("v.py", i * 200 + 1, i * 200 + 200), false).map(|s| (round, i, s.level)));
            }
        }
        assert_eq!(notes, vec![(1, 2, 1), (1, 5, 2)], "{notes:?}");
    }

    #[test]
    fn a_change_starts_it_over_and_read_edit_read_is_silent() {
        let mut w = SweepWatch::default();
        for i in 0..30 {
            assert!(w.step(&read("a.rs", 1, 100), i % 2 == 1).is_none(), "{i}");
        }
        // Two reads again, a change, two more: never three together.
        let mut w = SweepWatch::default();
        for _ in 0..3 {
            for _ in 0..3 {
                assert!(w.step(&read("a.rs", 1, 100), false).is_none());
            }
            assert!(w.step(&read("b.rs", 1, 10), true).is_none());
        }
    }

    #[test]
    fn lines_mostly_new_are_not_again_and_files_are_counted_apart() {
        let mut w = SweepWatch::default();
        w.step(&read("a.rs", 1, 100), false);
        // Half of each read is new (under half seen): not a read again.
        for i in 1..10 {
            assert!(w.step(&read("a.rs", i * 60 + 41, i * 60 + 140), false).is_none(), "{i}");
        }
        let mut w = SweepWatch::default();
        for round in 0..3 {
            assert!(w.step(&read("a.rs", 1, 50), false).is_none(), "a {round}");
            assert!(w.step(&read("b.rs", 1, 50), false).is_none(), "b {round}");
        }
    }

    #[test]
    fn the_notes_get_stronger_to_a_most_and_the_turn_is_never_ended() {
        let mut w = SweepWatch::default();
        let mut levels = vec![];
        for _ in 0..40 {
            levels.extend(w.step(&read("v.py", 1, 200), false).map(|s| s.level));
        }
        assert_eq!(levels, vec![1, 2, 3, 4], "no fifth note: {levels:?}");
    }

    #[test]
    fn a_page_of_one_line_and_a_start_after_the_end_do_not_panic() {
        let mut w = SweepWatch::default();
        for _ in 0..5 {
            w.step(&read("a.rs", 7, 7), false);
            w.step(&read("a.rs", 9, 3), false);
        }
    }
}
