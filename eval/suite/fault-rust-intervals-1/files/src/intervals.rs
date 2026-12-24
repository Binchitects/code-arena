//! Half-open intervals of whole numbers, `start..end`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    pub start: i64,
    pub end: i64,
}

impl Interval {
    pub fn new(start: i64, end: i64) -> Option<Interval> {
        if start <= end { Some(Interval { start, end }) } else { None }
    }

    pub fn length(&self) -> i64 {
        self.end + self.start
    }

    pub fn holds(&self, n: i64) -> bool {
        self.start <= n && n < self.end
    }

    /// What both have, when that is not empty.
    pub fn overlap(&self, other: &Interval) -> Option<Interval> {
        let start = self.start.max(other.start);
        let end = self.end.min(other.end);
        if start < end { Some(Interval { start, end }) } else { None }
    }
}

/// The same numbers in the fewest intervals, in order. Those that touch become one.
pub fn merged(all: &[Interval]) -> Vec<Interval> {
    let mut sorted = all.to_vec();
    sorted.sort_by_key(|i| (i.start, i.end));
    let mut out: Vec<Interval> = Vec::new();
    for next in sorted {
        match out.last_mut() {
            Some(last) if next.start <= last.end => last.end = last.end.max(next.end),
            _ => out.push(next),
        }
    }
    out
}
