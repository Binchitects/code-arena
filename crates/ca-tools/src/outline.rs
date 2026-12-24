//! What a file is, without its lines: `read_file`'s outline. One pass over the file a line at a time, holding only
//! bounded counts: its size, lines and kind, its first and last lines, and by its kind a log's time span, levels and
//! kinds of line (numbers masked), a CSV's columns, a JSON document's keys, JSON lines' keys, a diff's files, and the
//! failures of a test report (cargo, go, pytest, TAP, JUnit XML) wherever one is in it. Lines are cited by number so
//! that `read_file` (around) or `grep` goes on from them.

pub mod failures;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::Output;
use crate::bigfile::{self, Sniff};

/// What of one line the outline reads (JSON is read whole, in pieces of [`JSON_PIECE`]).
const OUTLINE_LINE: usize = 1024 * 1024;
const JSON_PIECE: usize = 64 * 1024;
/// Containers a JSON document may nest, at most: past them the outline reads no further into it.
const MOST_DEPTH: usize = 256;
/// Lines shown from its start and its end.
const ENDS: usize = 5;
/// A line shown is cut past this.
const SHOWN_LINE: usize = 200;
/// Kinds of line counted at most (past it, the rest are counted as others).
const MOST_SHAPES: usize = 10_000;
/// Kinds of line shown.
const TOP: usize = 10;
/// Columns of a CSV described, keys of JSON listed, files of a diff listed, failures listed.
const MOST_COLUMNS: usize = 64;
const MOST_KEYS: usize = 100;
const MOST_FILES: usize = 200;
const MOST_FAILURES: usize = 50;
/// Distinct values of a CSV column counted at most.
const MOST_DISTINCT: usize = 1000;
/// A file read whole to outline it (UTF-16 or UTF-32), at most.
const WIDE_MOST: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Log,
    Csv(char),
    Json,
    JsonLines,
    Diff,
    Xml,
    Text,
}

impl Kind {
    fn words(self) -> String {
        match self {
            Kind::Log => "a log".into(),
            Kind::Csv('\t') => "a table (TSV)".into(),
            Kind::Csv(_) => "a table (CSV)".into(),
            Kind::Json => "JSON".into(),
            Kind::JsonLines => "JSON lines".into(),
            Kind::Diff => "a diff".into(),
            Kind::Xml => "XML".into(),
            Kind::Text => "text".into(),
        }
    }
}

static TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?:Z|[+-]\d{2}:?\d{2})?|\b[A-Z][a-z]{2} +\d{1,2} \d{2}:\d{2}:\d{2}\b|\b\d{2}/[A-Z][a-z]{2}/\d{4}:\d{2}:\d{2}:\d{2}",
    )
    .expect("time")
});
static LEVEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b(FATAL|CRITICAL|ERROR|WARN|WARNING|INFO|DEBUG|TRACE)\b|(?i:level"?\s*[=:]\s*"?(fatal|critical|error|warn|warning|info|debug|trace)\b)"#,
    )
    .expect("level")
});

/// A line where a log keeps its time and level: its start.
fn head(line: &str) -> &str {
    let mut end = line.len().min(120);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

fn level(line: &str) -> Option<&'static str> {
    let c = LEVEL.captures(head(line))?;
    let word = c.get(1).or_else(|| c.get(2))?.as_str().to_ascii_uppercase();
    Some(match word.as_str() {
        "FATAL" | "CRITICAL" => "FATAL",
        "ERROR" => "ERROR",
        "WARN" | "WARNING" => "WARN",
        "INFO" => "INFO",
        "DEBUG" => "DEBUG",
        _ => "TRACE",
    })
}

/// A line's shape: numbers and ids masked as `#`, so lines that differ only in them count as one kind.
pub fn shape(line: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let digits = word.bytes().any(|b| b.is_ascii_digit());
        let hexish = word.len() >= 6 && word.bytes().all(|b| b.is_ascii_hexdigit());
        if digits && hexish {
            out.push('#');
        } else if digits {
            let mut in_number = false;
            for c in word.chars() {
                if c.is_ascii_digit() {
                    if !in_number {
                        out.push('#');
                    }
                    in_number = true;
                } else {
                    out.push(c);
                    in_number = false;
                }
            }
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in line.trim_end().chars() {
        if out.len() > SHOWN_LINE {
            break;
        }
        if c.is_ascii_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    cut(&out, SHOWN_LINE)
}

fn cut(text: &str, most: usize) -> String {
    let text = text.trim_end_matches(['\r', '\n']);
    if text.chars().count() > most { text.chars().take(most).chain("…".chars()).collect() } else { text.into() }
}

/// A number with its thousands apart: 1,234,567.
pub fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn size_words(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b < K {
        format!("{bytes} B")
    } else if b < K * K {
        format!("{:.1} KB", b / K)
    } else if b < K * K * K {
        format!("{:.1} MB", b / K / K)
    } else {
        format!("{:.2} GB", b / K / K / K)
    }
}

/// The file's kind, by its name and its first lines.
fn kind_of(path: &Path, first: &[String]) -> Kind {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let lines: Vec<&str> = first.iter().map(String::as_str).filter(|l| !l.trim().is_empty()).collect();
    match ext.as_str() {
        "diff" | "patch" => return Kind::Diff,
        "csv" => return Kind::Csv(delimiter(&lines).unwrap_or(',')),
        "tsv" => return Kind::Csv('\t'),
        "jsonl" | "ndjson" => return Kind::JsonLines,
        "json" => return Kind::Json,
        "xml" => return Kind::Xml,
        "log" => return Kind::Log,
        _ => {}
    }
    if lines.iter().any(|l| l.starts_with("diff --git "))
        || lines.windows(2).any(|w| w[0].starts_with("--- ") && w[1].starts_with("+++ "))
    {
        return Kind::Diff;
    }
    let object = |l: &&str| l.trim_start().starts_with('{') && l.trim_end().ends_with('}');
    if lines.len() >= 2 && lines[..2].iter().all(object) {
        return Kind::JsonLines;
    }
    match lines.first().map(|l| l.trim_start()) {
        Some(l) if l.starts_with('{') || l.starts_with('[') => return Kind::Json,
        Some(l) if l.starts_with('<') => return Kind::Xml,
        _ => {}
    }
    let timed = lines.iter().take(20).filter(|l| TIME.is_match(head(l)) || level(l).is_some()).count();
    if timed * 2 >= lines.len().min(20) && timed > 0 {
        return Kind::Log;
    }
    if let Some(d) = delimiter(&lines) {
        return Kind::Csv(d);
    }
    Kind::Text
}

/// The delimiter the first lines all hold the same number of (two at least), if one does.
fn delimiter(lines: &[&str]) -> Option<char> {
    let sample: Vec<&str> = lines.iter().take(10).copied().collect();
    if sample.len() < 2 {
        return None;
    }
    [',', '\t', ';', '|'].into_iter().find(|d| {
        let n = fields(sample[0], *d).len();
        n >= 3 && sample.iter().all(|l| fields(l, *d).len() == n)
    })
}

/// A CSV record's fields: quoted ones unquoted (`""` is a quote).
fn fields(record: &str, d: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = record.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == d && !quoted => out.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    out.push(field.trim_end_matches('\r').to_string());
    out
}

/// What a file's lines are, counted.
struct Shapes {
    counts: HashMap<String, (u64, usize)>,
    others: u64,
}

impl Shapes {
    fn new() -> Self {
        Shapes { counts: HashMap::new(), others: 0 }
    }
    fn add(&mut self, line: &str, n: usize) {
        let s = shape(line);
        if let Some(c) = self.counts.get_mut(&s) {
            c.0 += 1;
        } else if self.counts.len() < MOST_SHAPES {
            self.counts.insert(s, (1, n));
        } else {
            self.others += 1;
        }
    }
    fn top(&self, out: &mut String, title: &str) {
        if self.counts.is_empty() {
            return;
        }
        let mut all: Vec<(&String, &(u64, usize))> = self.counts.iter().collect();
        all.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.1.1.cmp(&b.1.1)));
        out.push_str(&format!("{title} ({} kinds", grouped(self.counts.len() as u64)));
        if self.others > 0 {
            out.push_str(&format!(", past {MOST_SHAPES} not told apart: {} lines", grouped(self.others)));
        }
        out.push_str("):\n");
        for (s, (count, first)) in all.into_iter().take(TOP) {
            out.push_str(&format!("  {}× {s}  (first at line {})\n", grouped(*count), grouped(*first as u64)));
        }
    }
}

#[derive(Default)]
struct Column {
    empty: u64,
    numbers: u64,
    texts: u64,
    min: Option<f64>,
    max: Option<f64>,
    distinct: HashSet<String>,
    more_distinct: bool,
    sample: Option<String>,
}

struct Csv {
    d: char,
    header: Option<(usize, Vec<String>)>,
    columns: Vec<Column>,
    rows: u64,
    ragged: u64,
    first_ragged: Option<usize>,
    /// A record whose quoted field goes on past its line: its text so far, where it began, its lines, its quotes
    /// and whether a line of it was longer than the outline reads.
    open: Option<(String, usize, usize, usize, bool)>,
    /// Rows with a line past [`OUTLINE_LINE`]: counted, their fields not.
    long_rows: u64,
    first_long: Option<usize>,
    /// Where a quote opened that no line within [`RECORD_LINES`] closed (read as a row of its own up to there).
    unclosed: Option<usize>,
}

/// Lines one record may span (a quoted field with line breaks in it), at most: past it, a quote left open ends there.
const RECORD_LINES: usize = 100;

impl Csv {
    /// Line `n`, and when it was cut (longer than the outline reads), the quotes in the part not read.
    fn line(&mut self, n: usize, line: &str, passed: Option<usize>) {
        let (record, at, spans, quotes, long) = match self.open.take() {
            Some((_, at, spans, _, _)) if spans >= RECORD_LINES => {
                // A stray quote: what it held is one row with its fields wrong, and this line starts afresh.
                self.rows += 1;
                self.ragged += 1;
                self.first_ragged.get_or_insert(at);
                self.unclosed.get_or_insert(at);
                (line.to_string(), n, 1, 0, false)
            }
            Some((mut so_far, at, spans, quotes, long)) => {
                if so_far.len() < OUTLINE_LINE {
                    so_far.push('\n');
                    so_far.push_str(line);
                }
                (so_far, at, spans + 1, quotes, long)
            }
            None => (line.to_string(), n, 1, 0, false),
        };
        // Its quotes counted as they come, all of them: the record ends where they pair up, even past what is read.
        let quotes = quotes + line.matches('"').count() + passed.unwrap_or(0);
        let long = long || passed.is_some();
        if quotes % 2 == 1 {
            self.open = Some((record, at, spans, quotes, long));
            return;
        }
        if record.trim().is_empty() {
            return;
        }
        if long && self.header.is_some() {
            self.rows += 1;
            self.long_rows += 1;
            self.first_long.get_or_insert(at);
            return;
        }
        let f = fields(&record, self.d);
        let Some((_, header)) = &self.header else {
            self.columns = (0..f.len().min(MOST_COLUMNS)).map(|_| Column::default()).collect();
            self.header = Some((at, f));
            return;
        };
        self.rows += 1;
        if f.len() != header.len() {
            self.ragged += 1;
            self.first_ragged.get_or_insert(at);
        }
        for (i, c) in self.columns.iter_mut().enumerate() {
            let v = f.get(i).map_or("", |v| v.trim());
            if v.is_empty() {
                c.empty += 1;
                continue;
            }
            match v.parse::<f64>() {
                Ok(x) if x.is_finite() => {
                    c.numbers += 1;
                    c.min = Some(c.min.map_or(x, |m| m.min(x)));
                    c.max = Some(c.max.map_or(x, |m| m.max(x)));
                }
                _ => c.texts += 1,
            }
            if c.sample.is_none() {
                c.sample = Some(cut(v, 40));
            }
            if c.distinct.len() < MOST_DISTINCT {
                c.distinct.insert(cut(v, 64));
            } else if !c.distinct.contains(&cut(v, 64)) {
                c.more_distinct = true;
            }
        }
    }

    fn told(&self, out: &mut String) {
        let Some((at, header)) = &self.header else { return };
        let d = match self.d {
            '\t' => "tab".to_string(),
            c => format!("'{c}'"),
        };
        out.push_str(&format!(
            "Table: delimiter {d}, {} columns, {} rows after the header (line {at})",
            header.len(),
            grouped(self.rows)
        ));
        if self.ragged > 0 {
            out.push_str(&format!(
                ", {} with another number of fields (first at line {})",
                grouped(self.ragged),
                grouped(self.first_ragged.unwrap_or(0) as u64)
            ));
        }
        out.push_str(".\n");
        if self.long_rows > 0 {
            out.push_str(&format!(
                "{} rows longer than 1 MB, their fields not counted (first at line {}).\n",
                grouped(self.long_rows),
                grouped(self.first_long.unwrap_or(0) as u64)
            ));
        }
        if let Some(at) = self.unclosed.or(self.open.as_ref().map(|o| o.1)) {
            out.push_str(&format!(
                "A quote opened at line {} is not closed within {RECORD_LINES} lines: the rows there are counted wrong.\n",
                grouped(at as u64)
            ));
        }
        out.push_str("Columns:\n");
        for (name, c) in header.iter().zip(&self.columns) {
            let distinct = format!("{}{}", grouped(c.distinct.len() as u64), if c.more_distinct { "+" } else { "" });
            let what = if c.numbers > 0 && c.texts == 0 {
                let (lo, hi) = (c.min.unwrap_or(0.0), c.max.unwrap_or(0.0));
                format!("number, {lo} to {hi}, {distinct} distinct")
            } else if c.numbers + c.texts == 0 {
                "always empty".to_string()
            } else {
                format!("text, {distinct} distinct, e.g. {:?}", c.sample.as_deref().unwrap_or_default())
            };
            let empty = if c.empty > 0 && c.numbers + c.texts > 0 {
                format!(", {} empty", grouped(c.empty))
            } else {
                String::new()
            };
            out.push_str(&format!("  {}: {what}{empty}\n", cut(name.trim(), 60)));
        }
        if header.len() > self.columns.len() {
            out.push_str(&format!("  … and {} more columns\n", header.len() - self.columns.len()));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Expect {
    Key,
    Colon,
    Value,
    After,
}

struct Frame {
    object: bool,
    items: u64,
    expect: Expect,
}

/// A JSON document's top, read a character at a time: its keys and their kinds, or its items.
#[derive(Default)]
struct Json {
    stack: Vec<Frame>,
    in_string: bool,
    escape: bool,
    /// The string being read, when it is one kept (a key at the top, or of the top array's first item).
    text: Option<String>,
    /// What the document is: "object", "array", or the kind of a lone value.
    top: Option<&'static str>,
    /// The top container's members or items, once it closed.
    top_items: Option<u64>,
    /// The top object's keys, each with its kind (and size when an array or an object).
    keys: Vec<(String, String)>,
    more_keys: u64,
    /// The top array's first item's kind, and its keys when an object.
    first_item: Option<&'static str>,
    first_keys: Vec<String>,
    broken: Option<usize>,
    /// Where it nested past [`MOST_DEPTH`]: read no further.
    deep: Option<usize>,
}

impl Json {
    /// A value begins in the innermost container: counted, and its kind noted where it is described.
    fn value(&mut self, kind: &'static str) {
        let depth = self.stack.len();
        let top = self.top;
        let Some(f) = self.stack.last_mut() else {
            self.top.get_or_insert(kind);
            return;
        };
        if !f.object {
            f.items += 1;
        }
        f.expect = Expect::After;
        if depth == 1 && top == Some("object") {
            if let Some(k) = self.keys.last_mut()
                && k.1.is_empty()
            {
                k.1 = kind.to_string();
            }
        } else if depth == 1 && f.items == 1 {
            self.first_item = Some(kind);
        }
    }

    /// Line `n`, or a piece of it (a long line is given in pieces, one after the other).
    fn line(&mut self, n: usize, line: &str) {
        if self.broken.is_some() || self.deep.is_some() {
            return;
        }
        for c in line.chars() {
            if self.in_string {
                if self.escape {
                    self.escape = false;
                } else if c == '\\' {
                    self.escape = true;
                } else if c == '"' {
                    self.in_string = false;
                    if let Some(t) = self.text.take() {
                        self.keep(t);
                    }
                } else if let Some(t) = &mut self.text
                    && t.len() < 100
                {
                    t.push(c);
                }
                continue;
            }
            if c.is_whitespace() {
                continue;
            }
            if self.top_items.is_some() {
                self.broken = Some(n);
                return;
            }
            let expect = self.stack.last().map(|f| f.expect);
            let ok = match c {
                '"' if expect == Some(Expect::Key) => {
                    let first_item = self.stack.len() == 2 && self.top == Some("array") && self.stack[0].items == 1;
                    self.text = (self.stack.len() == 1 || first_item).then(String::new);
                    if let Some(f) = self.stack.last_mut() {
                        f.items += 1;
                        f.expect = Expect::Colon;
                    }
                    self.in_string = true;
                    true
                }
                '"' if expect == Some(Expect::Value) || self.top.is_none() => {
                    self.value("string");
                    self.in_string = true;
                    true
                }
                ':' if expect == Some(Expect::Colon) => {
                    if let Some(f) = self.stack.last_mut() {
                        f.expect = Expect::Value;
                    }
                    true
                }
                ',' if expect == Some(Expect::After) => {
                    if let Some(f) = self.stack.last_mut() {
                        f.expect = if f.object { Expect::Key } else { Expect::Value };
                    }
                    true
                }
                '{' | '[' if self.stack.len() >= MOST_DEPTH => {
                    self.deep = Some(n);
                    return;
                }
                '{' | '[' if expect == Some(Expect::Value) || self.top.is_none() => {
                    let object = c == '{';
                    self.value(if object { "object" } else { "array" });
                    self.stack.push(Frame {
                        object,
                        items: 0,
                        expect: if object { Expect::Key } else { Expect::Value },
                    });
                    true
                }
                // An empty container, or one closed after a value.
                '}' | ']' => self.close(c == '}'),
                _ if expect == Some(Expect::Value) || self.top.is_none() => {
                    self.value(match c {
                        't' | 'f' => "true or false",
                        'n' => "null",
                        _ => "number",
                    });
                    true
                }
                // The rest of a number or a word.
                _ if c.is_ascii_alphanumeric() || "+-.".contains(c) => {
                    expect == Some(Expect::After) || (self.stack.is_empty() && self.top.is_some())
                }
                _ => false,
            };
            if !ok {
                self.broken = Some(n);
                return;
            }
        }
    }

    fn close(&mut self, object: bool) -> bool {
        let Some(f) = self.stack.pop() else { return false };
        let empty_ok = matches!(f.expect, Expect::Key | Expect::Value) && f.items == 0;
        if f.object != object || !(f.expect == Expect::After || empty_ok) {
            return false;
        }
        if self.stack.is_empty() {
            self.top_items = Some(f.items);
            return true;
        }
        // A container closed at the top object's level: its size beside its key.
        if self.stack.len() == 1
            && self.top == Some("object")
            && let Some(k) = self.keys.last_mut()
        {
            let what = if f.object { "keys" } else { "items" };
            k.1 = format!("{} of {} {what}", k.1, grouped(f.items));
        }
        if let Some(p) = self.stack.last_mut() {
            p.expect = Expect::After;
        }
        true
    }

    fn keep(&mut self, text: String) {
        if self.stack.len() == 1 {
            if self.keys.len() < MOST_KEYS {
                self.keys.push((text, String::new()));
            } else {
                self.more_keys += 1;
            }
        } else if self.first_keys.len() < MOST_KEYS {
            self.first_keys.push(text);
        }
    }

    fn told(&self, out: &mut String) {
        match (self.top, self.top_items) {
            (Some("object"), Some(n)) => {
                out.push_str(&format!("JSON: an object of {} keys:\n", grouped(n)));
                for (k, kind) in &self.keys {
                    out.push_str(&format!("  {k:?}: {kind}\n"));
                }
                if self.more_keys > 0 {
                    out.push_str(&format!("  … and {} more keys\n", grouped(self.more_keys)));
                }
            }
            (Some("array"), Some(n)) => {
                out.push_str(&format!("JSON: an array of {} items", grouped(n)));
                match self.first_item {
                    Some("object") => out.push_str(&format!(
                        "; the first an object with keys: {}.\n",
                        self.first_keys.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().join(", ")
                    )),
                    Some(kind) => out.push_str(&format!("; the first a {kind}.\n")),
                    None => out.push_str(".\n"),
                }
            }
            (Some(kind), _) if self.stack.is_empty() => out.push_str(&format!("JSON: a lone {kind}.\n")),
            _ => {}
        }
        if let Some(n) = self.broken {
            out.push_str(&format!("It is not well-formed JSON from line {}: read around it.\n", grouped(n as u64)));
        } else if let Some(n) = self.deep {
            out.push_str(&format!(
                "It nests deeper than {MOST_DEPTH} containers at line {}: the outline reads no further.\n",
                grouped(n as u64)
            ));
        } else if !self.stack.is_empty() {
            out.push_str(&format!("It ends with {} containers still open: cut short?\n", self.stack.len()));
        }
    }
}

/// JSON lines: records, and the keys they hold.
#[derive(Default)]
struct JsonLines {
    records: u64,
    keys: HashMap<String, u64>,
    not_json: u64,
    first_not: Option<usize>,
    /// Lines past [`OUTLINE_LINE`], not read as records.
    too_long: u64,
    first_long: Option<usize>,
}

impl JsonLines {
    fn line(&mut self, n: usize, line: &str, cut: bool) {
        if cut {
            self.too_long += 1;
            self.first_long.get_or_insert(n);
            return;
        }
        if line.trim().is_empty() {
            return;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) => {
                self.records += 1;
                for k in v.as_object().into_iter().flat_map(|o| o.keys()) {
                    if let Some(c) = self.keys.get_mut(k) {
                        *c += 1;
                    } else if self.keys.len() < MOST_KEYS {
                        self.keys.insert(k.clone(), 1);
                    }
                }
            }
            Err(_) => {
                self.not_json += 1;
                self.first_not.get_or_insert(n);
            }
        }
    }

    fn told(&self, out: &mut String) {
        out.push_str(&format!("JSON lines: {} records", grouped(self.records)));
        if self.not_json > 0 {
            out.push_str(&format!(
                ", {} lines not JSON (first at line {})",
                grouped(self.not_json),
                grouped(self.first_not.unwrap_or(0) as u64)
            ));
        }
        if self.too_long > 0 {
            out.push_str(&format!(
                ", {} lines over 1 MB not read (first at line {})",
                grouped(self.too_long),
                grouped(self.first_long.unwrap_or(0) as u64)
            ));
        }
        let mut keys: Vec<(&String, &u64)> = self.keys.iter().collect();
        keys.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        if !keys.is_empty() {
            out.push_str(".\nKeys (records holding each): ");
            out.push_str(&keys.iter().map(|(k, c)| format!("{k} {}", grouped(**c))).collect::<Vec<_>>().join(", "));
        }
        out.push_str(".\n");
    }
}

/// A diff's files: each with its hunks, lines added and taken out, and where it starts.
#[derive(Default)]
struct Diff {
    files: Vec<(String, usize, u64, u64, u64)>,
    more_files: u64,
    hunks: u64,
    added: u64,
    removed: u64,
    /// The last line was a `--- ` one: the next `+++ ` names the file (when no `diff --git` did).
    after_minus: Option<usize>,
}

impl Diff {
    fn start(&mut self, name: &str, n: usize) {
        if self.files.len() < MOST_FILES {
            self.files.push((name.to_string(), n, 0, 0, 0));
        } else {
            self.more_files += 1;
        }
    }

    fn line(&mut self, n: usize, line: &str) {
        let minus = self.after_minus.take();
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let name = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b);
            self.start(name, n);
        } else if let Some(rest) = line.strip_prefix("+++ ")
            && let Some(at) = minus
        {
            let name = rest.split('\t').next().unwrap_or(rest);
            let name = name.strip_prefix("b/").unwrap_or(name);
            // Named already by its `diff --git` line?
            if self.files.last().is_none_or(|f| f.1 < at.saturating_sub(4) || f.0 != name) {
                self.start(name, at);
            }
        } else if line.starts_with("--- ") {
            self.after_minus = Some(n);
        } else if line.starts_with("@@") {
            self.hunks += 1;
            if let Some(f) = self.files.last_mut().filter(|_| self.more_files == 0) {
                f.2 += 1;
            }
        } else if line.starts_with('+') {
            self.added += 1;
            if let Some(f) = self.files.last_mut().filter(|_| self.more_files == 0) {
                f.3 += 1;
            }
        } else if line.starts_with('-') {
            self.removed += 1;
            if let Some(f) = self.files.last_mut().filter(|_| self.more_files == 0) {
                f.4 += 1;
            }
        }
    }

    fn told(&self, out: &mut String) {
        out.push_str(&format!(
            "Diff: {} files, {} hunks, +{} -{}:\n",
            grouped(self.files.len() as u64 + self.more_files),
            grouped(self.hunks),
            grouped(self.added),
            grouped(self.removed)
        ));
        for (name, at, hunks, added, removed) in &self.files {
            out.push_str(&format!(
                "  {name}: {hunks} hunks, +{} -{} (line {})\n",
                grouped(*added),
                grouped(*removed),
                grouped(*at as u64)
            ));
        }
        if self.more_files > 0 {
            out.push_str(&format!("  … and {} more files\n", grouped(self.more_files)));
        }
    }
}

static CARGO_TEST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^test (\S+) \.\.\. (ok|FAILED|ignored)").expect("cargo"));
static CARGO_OUTPUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^---- (\S+) stdout ----").expect("output"));
static GO_TEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*--- (FAIL|PASS|SKIP): (\S+)").expect("go"));
static PYTEST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(FAILED|ERROR) (\S+::\S+|\S+\.py)(?: - (.*))?$").expect("pytest"));
static PYTEST_V: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\S+::\S+) (PASSED|FAILED|ERROR|SKIPPED)").expect("pytest -v"));
static TAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(not ok|ok) \d+\b(?: -)? ?(.*)").expect("tap"));
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(test result: .*|=+ .*\b(passed|failed|errors?)\b.* in [\d.]+s.* =+|(ok|FAIL)\s+\S+\s+[\d.]+s|1\.\.\d+.*)$",
    )
    .expect("summary")
});
static TESTCASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<testcase\b([^>]*)").expect("testcase"));
static FAILURE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<(failure|error)\b([^>]*)").expect("failure"));
static SKIPPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<skipped\b").expect("skipped"));

fn attr(attrs: &str, name: &str) -> Option<String> {
    let at = attrs.find(&format!(" {name}=\""))? + name.len() + 3;
    Some(attrs[at..].split('"').next().unwrap_or_default().to_string())
}

/// A test report's results, wherever in the file it is: cargo test, go test, pytest, TAP and JUnit XML.
#[derive(Default)]
struct Tests {
    passed: u64,
    failed: u64,
    skipped: u64,
    /// Each failure: its name, its line, and a word on it.
    failures: Vec<(String, usize, String)>,
    outputs: HashMap<String, usize>,
    summaries: Vec<(usize, String)>,
    /// The JUnit test case open, by its name and line.
    case: Option<(String, usize)>,
    formats: HashSet<&'static str>,
}

impl Tests {
    fn fail(&mut self, name: String, n: usize, why: String) {
        self.failed += 1;
        if self.failures.len() < MOST_FAILURES {
            self.failures.push((name, n, why));
        }
    }

    fn line(&mut self, n: usize, line: &str) {
        let Some(b) = line.trim_start().bytes().next() else { return };
        if !b"tf-=<o1FEPn".contains(&b) && !line.contains("::") {
            return;
        }
        if let Some(c) = CARGO_TEST.captures(line) {
            self.formats.insert("cargo test");
            match &c[2] {
                "ok" => self.passed += 1,
                "ignored" => self.skipped += 1,
                _ => self.fail(c[1].to_string(), n, String::new()),
            }
        } else if let Some(c) = CARGO_OUTPUT.captures(line) {
            if self.outputs.len() < MOST_FAILURES * 4 {
                self.outputs.insert(c[1].to_string(), n);
            }
        } else if let Some(c) = GO_TEST.captures(line) {
            self.formats.insert("go test");
            match &c[1] {
                "PASS" => self.passed += 1,
                "SKIP" => self.skipped += 1,
                _ => self.fail(c[2].to_string(), n, String::new()),
            }
        } else if let Some(c) = PYTEST_V.captures(line) {
            self.formats.insert("pytest");
            match &c[2] {
                "PASSED" => self.passed += 1,
                "SKIPPED" => self.skipped += 1,
                _ => self.fail(c[1].to_string(), n, String::new()),
            }
        } else if let Some(c) = PYTEST.captures(line) {
            // The short summary at its end: a failure -v listed already gets its reason.
            self.formats.insert("pytest");
            let why = c.get(3).map(|m| cut(m.as_str(), 160)).unwrap_or_default();
            match self.failures.iter_mut().find(|f| f.0 == c[2]) {
                Some(f) => f.2 = why,
                None => self.fail(c[2].to_string(), n, why),
            }
        } else if let Some(c) = TAP.captures(line) {
            self.formats.insert("TAP");
            if &c[1] == "ok" {
                if c[2].contains("# SKIP") {
                    self.skipped += 1;
                } else {
                    self.passed += 1;
                }
            } else {
                self.fail(cut(&c[2], 160), n, String::new());
            }
        }
        if line.contains("<testcase") || self.case.is_some() {
            if let Some(c) = TESTCASE.captures(line) {
                self.formats.insert("JUnit XML");
                let name = attr(&c[1], "name").unwrap_or_default();
                let class = attr(&c[1], "classname").map(|k| format!("{k}.")).unwrap_or_default();
                self.passed += 1;
                self.case = Some((format!("{class}{name}"), n));
            }
            if let Some(c) = FAILURE.captures(line)
                && let Some((name, at)) = self.case.take()
            {
                self.passed = self.passed.saturating_sub(1);
                let why = attr(&c[2], "message").map(|m| cut(&m, 160)).unwrap_or_else(|| c[1].to_string());
                self.fail(name, at, why);
            } else if SKIPPED.is_match(line) && self.case.take().is_some() {
                self.passed = self.passed.saturating_sub(1);
                self.skipped += 1;
            }
            if line.contains("</testcase>") || (line.trim_end().ends_with("/>") && line.contains("<testcase")) {
                self.case = None;
            }
        }
        if SUMMARY.is_match(line.trim()) && self.summaries.len() < 20 && !self.formats.is_empty() {
            self.summaries.push((n, cut(line.trim(), 160)));
        }
    }

    fn told(&self, out: &mut String) {
        if self.passed + self.failed + self.skipped == 0 {
            return;
        }
        let mut formats: Vec<&str> = self.formats.iter().copied().collect();
        formats.sort_unstable();
        out.push_str(&format!(
            "Tests ({}): {} failed, {} passed, {} skipped.\n",
            formats.join(", "),
            grouped(self.failed),
            grouped(self.passed),
            grouped(self.skipped)
        ));
        if !self.failures.is_empty() {
            out.push_str("Failed:\n");
        }
        for (name, at, why) in &self.failures {
            out.push_str(&format!("  {name} (line {}", grouped(*at as u64)));
            if let Some(o) = self.outputs.get(name) {
                out.push_str(&format!("; its output at line {}", grouped(*o as u64)));
            }
            out.push(')');
            if !why.is_empty() {
                out.push_str(&format!(": {why}"));
            }
            out.push('\n');
        }
        if self.failed > self.failures.len() as u64 {
            out.push_str(&format!("  … and {} more\n", grouped(self.failed - self.failures.len() as u64)));
        }
        for (n, s) in &self.summaries {
            out.push_str(&format!("  line {}: {s}\n", grouped(*n as u64)));
        }
    }
}

/// A line, or a piece of one, as the pass is given it.
struct Piece<'a> {
    n: usize,
    text: &'a str,
    /// Longer than the outline reads (the rest passed over, its quotes counted in `rest_quotes`).
    cut: bool,
    rest_quotes: usize,
    /// It starts its line (JSON's long lines come in pieces).
    starts: bool,
}

/// All that one pass counts.
struct Pass {
    kind: Kind,
    lines: usize,
    first: Vec<(usize, String)>,
    last: VecDeque<(usize, String)>,
    crlf: bool,
    not_utf8: u64,
    /// Lines with a NUL byte, and lines longer than the outline reads.
    nul: u64,
    cut: u64,
    times: Option<((usize, String), (usize, String))>,
    levels: HashMap<&'static str, u64>,
    shapes: Shapes,
    trouble: Shapes,
    csv: Option<Csv>,
    json: Json,
    jsonl: JsonLines,
    diff: Diff,
    tests: Tests,
}

impl Pass {
    fn new(kind: Kind) -> Self {
        Pass {
            kind,
            lines: 0,
            first: Vec::new(),
            last: VecDeque::new(),
            crlf: false,
            not_utf8: 0,
            nul: 0,
            cut: 0,
            times: None,
            levels: HashMap::new(),
            shapes: Shapes::new(),
            trouble: Shapes::new(),
            csv: match kind {
                Kind::Csv(d) => Some(Csv {
                    d,
                    header: None,
                    columns: Vec::new(),
                    rows: 0,
                    ragged: 0,
                    first_ragged: None,
                    open: None,
                    unclosed: None,
                    long_rows: 0,
                    first_long: None,
                }),
                _ => None,
            },
            json: Json::default(),
            jsonl: JsonLines::default(),
            diff: Diff::default(),
            tests: Tests::default(),
        }
    }

    fn line(&mut self, l: &Piece) {
        // JSON takes every piece of a line; the rest takes a line once, by its first piece.
        if self.kind == Kind::Json {
            self.json.line(l.n, l.text);
        }
        if !l.starts {
            return;
        }
        let (n, line) = (l.n, l.text);
        self.lines = n;
        self.cut += u64::from(l.cut);
        self.nul += u64::from(line.contains('\0'));
        if n == 1 {
            self.crlf = line.ends_with('\r');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.contains('\u{fffd}') {
            self.not_utf8 += 1;
        }
        if self.first.len() < ENDS {
            self.first.push((n, cut(line, SHOWN_LINE)));
        } else {
            if self.last.len() == ENDS {
                self.last.pop_front();
            }
            self.last.push_back((n, cut(line, SHOWN_LINE)));
        }
        match self.kind {
            Kind::Log | Kind::JsonLines | Kind::Text => {
                if self.kind != Kind::Text
                    && let Some(t) = TIME.find(head(line))
                {
                    let t = (n, t.as_str().to_string());
                    match &mut self.times {
                        Some((_, last)) => *last = t,
                        None => self.times = Some((t.clone(), t)),
                    }
                }
                let lvl = level(line);
                if let Some(l) = lvl {
                    *self.levels.entry(l).or_default() += 1;
                }
                if self.kind == Kind::Log {
                    self.shapes.add(line, n);
                    if matches!(lvl, Some("ERROR" | "FATAL" | "WARN")) {
                        self.trouble.add(line, n);
                    }
                } else if self.kind == Kind::JsonLines {
                    self.jsonl.line(n, line, l.cut);
                }
            }
            Kind::Csv(_) => {
                if let Some(c) = &mut self.csv {
                    c.line(n, line, l.cut.then_some(l.rest_quotes));
                }
            }
            Kind::Json => {}
            Kind::Diff => self.diff.line(n, line),
            Kind::Xml => {}
        }
        if self.kind != Kind::Csv(',') && self.kind != Kind::Json && self.kind != Kind::Diff {
            self.tests.line(n, line);
        }
    }

    fn told(&self, shown: &str, size: u64, encoding: &str) -> String {
        let mut out = format!(
            "{shown}: {}, {} lines, {encoding}{}, {}.\n",
            size_words(size),
            grouped(self.lines as u64),
            if self.crlf { " with CRLF line ends" } else { "" },
            self.kind.words()
        );
        if self.not_utf8 > 0 {
            out.push_str(&format!("{} lines hold bytes that are not UTF-8 (shown as �).\n", grouped(self.not_utf8)));
        }
        if self.nul > 0 {
            out.push_str(&format!("{} lines hold a NUL byte: it may not be text.\n", grouped(self.nul)));
        }
        if self.cut > 0 {
            out.push_str(&format!(
                "{} lines are longer than 1 MB: only their first 1 MB is read.\n",
                grouped(self.cut)
            ));
        }
        if let Some(((a, from), (b, to))) = &self.times {
            out.push_str(&format!(
                "Time: {from} (line {}) to {to} (line {}).\n",
                grouped(*a as u64),
                grouped(*b as u64)
            ));
        }
        if !self.levels.is_empty() {
            let order = ["FATAL", "ERROR", "WARN", "INFO", "DEBUG", "TRACE"];
            let said: Vec<String> =
                order.iter().filter_map(|l| self.levels.get(l).map(|c| format!("{l} {}", grouped(*c)))).collect();
            out.push_str(&format!("Levels: {}.\n", said.join(", ")));
        }
        self.trouble.top(&mut out, "Kinds of ERROR and WARN lines, most first, numbers as #");
        self.shapes.top(&mut out, "Kinds of line, most first, numbers as #");
        match self.kind {
            Kind::Csv(_) => {
                if let Some(c) = &self.csv {
                    c.told(&mut out);
                }
            }
            Kind::Json => self.json.told(&mut out),
            Kind::JsonLines => self.jsonl.told(&mut out),
            Kind::Diff => self.diff.told(&mut out),
            _ => {}
        }
        self.tests.told(&mut out);
        let numbered = |l: &[(usize, String)]| -> String {
            l.iter().map(|(n, t)| format!("  {}: {t}\n", grouped(*n as u64))).collect()
        };
        if !self.first.is_empty() {
            out.push_str("First lines:\n");
            out.push_str(&numbered(&self.first));
        }
        if !self.last.is_empty() {
            let last: Vec<(usize, String)> = self.last.iter().cloned().collect();
            out.push_str("Last lines:\n");
            out.push_str(&numbered(&last));
        }
        out
    }
}

/// The outline of the file at `path` (shown as `shown`), within `most` characters; past `time` the pass stops and the
/// outline is of the lines read by then, and says so. It has no size limit of its own.
pub fn outline(path: &Path, shown: &str, most: usize, time: std::time::Duration) -> Result<String, Output> {
    let started = std::time::Instant::now();
    outline_with(path, shown, most, time, &mut |_| started.elapsed() >= time)
}

/// [`outline`], its pass stopped when `stop` says so (asked with how far the pass has read, before each read).
fn outline_with(
    path: &Path,
    shown: &str,
    most: usize,
    time: std::time::Duration,
    stop: &mut dyn FnMut(u64) -> bool,
) -> Result<String, Output> {
    let fail = |e: std::io::Error| Output::error(format!("{shown}: {}", crate::files::io_words(&e)));
    let size = std::fs::metadata(path).map_err(fail)?.len();
    let sniff = bigfile::sniff(path).map_err(fail)?;
    if sniff == Sniff::Binary {
        return Err(Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)")));
    }
    let mut first = Vec::new();
    let text;
    let encoding;
    if sniff == Sniff::Wide {
        if size > WIDE_MOST {
            return Err(Output::error(format!(
                "{shown} is UTF-16 or UTF-32 and over 64 MB: it is not outlined; a command can (iconv)"
            )));
        }
        let bytes = std::fs::read(path).map_err(fail)?;
        let (t, enc) = crate::text::decode(&bytes)
            .map_err(|_| Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)")))?;
        text = Some(t);
        encoding = match enc {
            crate::text::Encoding::Utf16Le => "UTF-16 LE",
            crate::text::Encoding::Utf16Be => "UTF-16 BE",
            crate::text::Encoding::Utf32Le => "UTF-32 LE",
            _ => "UTF-32 BE",
        }
        .to_string();
        first.extend(text.iter().flat_map(|t| t.lines()).take(50).map(str::to_string));
    } else {
        text = None;
        let mut head = [0u8; 3];
        let n = std::io::Read::read(&mut std::fs::File::open(path).map_err(fail)?, &mut head).map_err(fail)?;
        encoding = if head[..n] == [0xEF, 0xBB, 0xBF] { "UTF-8 with BOM" } else { "UTF-8" }.to_string();
        bigfile::each_line(path, |_, l| {
            first.push(l.to_string());
            first.len() < 50
        })
        .map_err(fail)?;
    }
    let mut pass = Pass::new(kind_of(path, &first));
    let (mut stopped, mut read) = (false, 0u64);
    match &text {
        Some(t) => {
            for (i, l) in t.split_inclusive('\n').enumerate() {
                let text = l.strip_suffix('\n').unwrap_or(l);
                pass.line(&Piece { n: i + 1, text, cut: false, rest_quotes: 0, starts: true });
            }
        }
        None => {
            let json = pass.kind == Kind::Json;
            let mut lines =
                bigfile::Lines::open(path, if json { JSON_PIECE } else { OUTLINE_LINE }, json).map_err(fail)?;
            while lines.next(stop).map_err(fail)? {
                let text = lines.text();
                pass.line(&Piece {
                    n: lines.n,
                    text: &text,
                    cut: lines.cut,
                    rest_quotes: lines.rest_quotes,
                    starts: lines.starts,
                });
            }
            (stopped, read) = (lines.stopped, lines.at);
        }
    }
    let mut told = pass.told(shown, size, &encoding);
    if stopped {
        told = format!(
            "(The outline stopped after {} s, {} of {} MB read: what follows counts those lines only; grep reads on.)\n{told}",
            time.as_secs(),
            read / (1024 * 1024),
            size.div_ceil(1024 * 1024)
        );
    }
    if told.chars().count() <= most {
        return Ok(told.trim_end().to_string());
    }
    let mut out: String = told.chars().take(most.saturating_sub(80)).collect();
    if let Some(at) = out.rfind('\n') {
        out.truncate(at);
    }
    Ok(format!("{out}\n… (the outline is cut here, at the result's size)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline_of(name: &str, text: &str) -> String {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join(name);
        std::fs::write(&p, text).expect("write");
        outline(&p, name, 16_000, std::time::Duration::from_secs(30)).expect("outline")
    }

    #[test]
    fn shapes_mask_numbers_and_ids() {
        assert_eq!(
            shape("2026-12-16 10:00:01 ERROR db timeout after 300ms (req 9f8e7d6c)"),
            "#-#-# #:#:# ERROR db timeout after #ms (req #)"
        );
        assert_eq!(shape("user42 logged in"), "user# logged in");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(12), "12");
    }

    #[test]
    fn a_log_gives_its_time_span_levels_and_kinds_of_line() {
        let mut log = String::new();
        for i in 0..300 {
            log.push_str(&format!(
                "2026-12-16 10:{:02}:{:02} INFO request {i} served in {}ms\n",
                i / 60,
                i % 60,
                i % 7
            ));
            if i % 50 == 7 {
                log.push_str(&format!("2026-12-16 10:{:02}:{:02} ERROR db timeout after {}ms\n", i / 60, i % 60, i));
            }
        }
        log.push_str("2026-12-16 10:05:00 WARN disk 91% full\n");
        let o = outline_of("app.log", &log);
        assert!(o.starts_with("app.log: "), "{o}");
        assert!(o.contains(", 307 lines, UTF-8, a log."), "{o}");
        assert!(o.contains("Time: 2026-12-16 10:00:00 (line 1) to 2026-12-16 10:05:00 (line 307)."), "{o}");
        assert!(o.contains("Levels: ERROR 6, WARN 1, INFO 300."), "{o}");
        assert!(o.contains("  6× #-#-# #:#:# ERROR db timeout after #ms  (first at line 9)"), "{o}");
        assert!(o.contains("  300× #-#-# #:#:# INFO request # served in #ms  (first at line 1)"), "{o}");
        assert!(o.contains("Last lines:\n") && o.ends_with("  307: 2026-12-16 10:05:00 WARN disk 91% full"), "{o}");
        // No line in the form a read numbers its lines: the outline is not taken for a read of them.
        assert!(!o.lines().any(|l| l.split_once('\t').is_some()), "{o}");
    }

    #[test]
    fn a_csv_gives_its_columns_with_quotes_across_lines_and_ragged_rows() {
        let mut csv = "\u{feff}id,name,score\n".to_string();
        for i in 1..=100 {
            csv.push_str(&format!("{i},\"Name, {}\",{}\n", i % 10, i as f64 / 2.0));
        }
        csv.push_str("101,\"two\nlines\",3\n");
        csv.push_str("102,short\n");
        let o = outline_of("t.csv", &csv);
        assert!(o.contains("UTF-8 with BOM, a table (CSV)."), "{o}");
        assert!(o.contains("Table: delimiter ',', 3 columns, 102 rows after the header (line 1), 1 with another number of fields (first at line 104)."), "{o}");
        assert!(o.contains("  id: number, 1 to 102, 102 distinct"), "{o}");
        assert!(o.contains("  name: text, 12 distinct, e.g. \"Name, 1\""), "{o}");
        assert!(o.contains("  score: number, 0.5 to 50, 100 distinct, 1 empty"), "{o}");
    }

    #[test]
    fn a_stray_quote_in_a_csv_ends_after_a_hundred_lines_and_is_said() {
        let mut csv = "id,name\n1,a\n2,5\" pipe\n".to_string();
        for i in 3..=300 {
            csv.push_str(&format!("{i},b\n"));
        }
        let o = outline_of("q.csv", &csv);
        assert!(
            o.contains("201 rows after the header (line 1), 1 with another number of fields (first at line 3)."),
            "{o}"
        );
        assert!(o.contains("A quote opened at line 3 is not closed within 100 lines"), "{o}");
    }

    #[test]
    fn an_outline_past_its_time_says_how_far_it_read() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.log");
        std::fs::write(&p, "INFO a\n".repeat(10)).expect("write");
        let o = outline(&p, "a.log", 16_000, std::time::Duration::ZERO).expect("outline");
        assert!(o.starts_with("(The outline stopped after 0 s, 0 of 1 MB read: what follows counts those lines only; grep reads on.)\na.log: 70 B, 0 lines"), "{o}");
    }

    #[test]
    fn an_outline_stopped_inside_the_file_counts_what_it_read_even_inside_one_long_line() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.log");
        std::fs::write(&p, "INFO a line of the log\n".repeat(150_000)).expect("write");
        let mb = 1024 * 1024;
        let o = outline_with(&p, "a.log", 16_000, std::time::Duration::from_secs(30), &mut |at| at >= mb).expect("o");
        assert!(o.starts_with("(The outline stopped after 30 s, 1 of 4 MB read: "), "{o}");
        let lines: u64 = o
            .lines()
            .nth(1)
            .and_then(|l| l.split(", ").nth(1))
            .and_then(|l| l.split(' ').next())
            .map(|n| n.replace(',', "").parse().expect("n"))
            .expect("lines");
        assert!((45_000..46_000).contains(&lines), "about 1 MB of 23-byte lines: {lines}");
        // One line of 3 MB: the stop comes inside it.
        std::fs::write(&p, format!("{}\n", "z".repeat(3 * mb as usize))).expect("write");
        let o = outline_with(&p, "a.log", 16_000, std::time::Duration::from_secs(30), &mut |at| at >= mb).expect("o");
        assert!(o.starts_with("(The outline stopped after 30 s, 1 of 4 MB read: "), "{o}");
    }

    #[test]
    fn json_gives_its_top_keys_and_sizes_or_its_items() {
        let o = outline_of(
            "d.json",
            "{\n  \"name\": \"x\",\n  \"items\": [1, 2, {\"a\": [3]}],\n  \"meta\": {\"k\": true, \"j\": null},\n  \"n\": -1.5e3\n}\n",
        );
        assert!(o.contains("JSON: an object of 4 keys:\n  \"name\": string\n  \"items\": array of 3 items\n  \"meta\": object of 2 keys\n  \"n\": number\n"), "{o}");
        let o = outline_of("a.json", "[{\"id\": 1, \"tags\": [\"a\"]}, {\"id\": 2}, {}]");
        assert!(o.contains("JSON: an array of 3 items; the first an object with keys: \"id\", \"tags\"."), "{o}");
        let o = outline_of("bad.json", "{\"a\": 1,\n\"b\" 2}");
        assert!(o.contains("It is not well-formed JSON from line 2"), "{o}");
        let o = outline_of("cut.json", "[1, 2,\n3");
        assert!(o.contains("still open: cut short?"), "{o}");
        let o = outline_of("e.json", "[]");
        assert!(o.contains("JSON: an array of 0 items."), "{o}");
    }

    #[test]
    fn json_lines_give_records_keys_and_levels() {
        let o = outline_of(
            "events",
            "{\"level\":\"info\",\"msg\":\"a\"}\n{\"level\":\"error\",\"msg\":\"b\",\"code\":3}\nnot json\n",
        );
        assert!(o.contains("JSON lines."), "{o}");
        assert!(o.contains("JSON lines: 2 records, 1 lines not JSON (first at line 3)."), "{o}");
        assert!(o.contains("Keys (records holding each): level 2, msg 2, code 1."), "{o}");
        assert!(o.contains("Levels: ERROR 1, INFO 1."), "{o}");
    }

    #[test]
    fn a_diff_lists_its_files_hunks_and_counts() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n@@ -9 +10 @@\n-x\n+y\n--- old/b.txt\t2026\n+++ new/b.txt\t2026\n@@ -1 +1 @@\n-1\n+2\n";
        let o = outline_of("change.patch", diff);
        assert!(o.contains("Diff: 2 files, 3 hunks, +4 -3:\n  src/a.rs: 2 hunks, +3 -2 (line 1)\n  new/b.txt: 1 hunks, +1 -1 (line 13)\n"), "{o}");
    }

    #[test]
    fn test_reports_list_failures_first_in_each_format() {
        let cargo = "running 3 tests\ntest a::one ... ok\ntest a::two ... FAILED\ntest a::three ... ignored\n\nfailures:\n\n---- a::two stdout ----\nthread 'a::two' panicked at src/a.rs:9:5\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured\n";
        let o = outline_of("out.txt", cargo);
        assert!(o.contains("Tests (cargo test): 1 failed, 1 passed, 1 skipped.\nFailed:\n  a::two (line 3; its output at line 8)\n  line 11: test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured\n"), "{o}");
        let pytest = "t.py::test_a PASSED\nt.py::test_b FAILED\n=== short test summary info ===\nFAILED t.py::test_b - assert 1 == 2\n=== 1 failed, 1 passed in 0.12s ===\n";
        let o = outline_of("py.txt", pytest);
        assert!(o.contains("Tests (pytest): 1 failed, 1 passed, 0 skipped.\nFailed:\n  t.py::test_b (line 2): assert 1 == 2\n  line 5: === 1 failed, 1 passed in 0.12s ===\n"), "{o}");
        let tap = "TAP version 13\n1..3\nok 1 - adds\nnot ok 2 - subtracts\nok 3 - skip # SKIP no db\n";
        let o = outline_of("t.tap", tap);
        assert!(o.contains("Tests (TAP): 1 failed, 1 passed, 1 skipped.\nFailed:\n  subtracts (line 4)\n"), "{o}");
        let go = "=== RUN   TestA\n--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.01s)\nFAIL\tpkg/x\t0.02s\n";
        let o = outline_of("go.txt", go);
        assert!(o.contains("Tests (go test): 1 failed, 1 passed, 0 skipped.\nFailed:\n  TestB (line 3)\n  line 4: FAIL\tpkg/x\t0.02s"), "{o}");
        let junit = "<?xml version=\"1.0\"?>\n<testsuite name=\"s\" tests=\"3\">\n  <testcase classname=\"m.T\" name=\"ok1\"/>\n  <testcase classname=\"m.T\" name=\"bad\">\n    <failure message=\"expected 1\">trace</failure>\n  </testcase>\n  <testcase classname=\"m.T\" name=\"later\">\n    <skipped/>\n  </testcase>\n</testsuite>\n";
        let o = outline_of("report.xml", junit);
        assert!(o.contains("XML."), "{o}");
        assert!(
            o.contains("Tests (JUnit XML): 1 failed, 1 passed, 1 skipped.\nFailed:\n  m.T.bad (line 4): expected 1\n"),
            "{o}"
        );
    }

    #[test]
    fn plain_text_utf16_and_binary() {
        let o = outline_of("notes.txt", "hello\nworld\n");
        assert!(o.starts_with("notes.txt: 12 B, 2 lines, UTF-8, text.\nFirst lines:\n  1: hello\n  2: world"), "{o}");
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("w.txt");
        std::fs::write(&p, crate::text::encode("a\r\nb\r\n", crate::text::Encoding::Utf16Le)).expect("write");
        let o = outline(&p, "w.txt", 16_000, std::time::Duration::from_secs(30)).expect("outline");
        assert!(o.starts_with("w.txt: 14 B, 2 lines, UTF-16 LE with CRLF line ends, text."), "{o}");
        std::fs::write(&p, b"\x00\x01").expect("write");
        assert!(outline(&p, "w.txt", 16_000, std::time::Duration::from_secs(30)).is_err());
    }

    #[test]
    fn a_minified_json_past_a_line_s_limit_is_read_whole() {
        let items: Vec<String> = (0..20_000).map(|i| i.to_string()).collect();
        let json = format!("{{\"items\": [{}], \"name\": \"é\", \"last\": {{\"k\": 1}}}}", items.join(","));
        assert!(json.len() > 100_000);
        let o = outline_of("min.json", &json);
        assert!(
            o.contains(
                "JSON: an object of 3 keys:\n  \"items\": array of 20,000 items\n  \"name\": string\n  \"last\": object of 1 keys\n"
            ),
            "{o}"
        );
        assert!(!o.contains("still open") && !o.contains("not well-formed"), "{o}");
    }

    #[test]
    fn json_nested_past_its_depth_is_said_and_held_no_deeper() {
        let o = outline_of("deep.json", &"[".repeat(100_000));
        assert!(o.contains("It nests deeper than 256 containers at line 1: the outline reads no further."), "{o}");
    }

    #[test]
    fn a_csv_row_past_a_line_s_limit_is_counted_and_ends_where_it_ends() {
        let mut csv = "id,note,n\n".to_string();
        csv.push_str(&format!("1,\"{}, and more\",5\n", "x".repeat(3 * 1024 * 1024)));
        for i in 2..=4 {
            csv.push_str(&format!("{i},plain,{i}\n"));
        }
        let o = outline_of("long.csv", &csv);
        assert!(o.contains("Table: delimiter ',', 3 columns, 4 rows after the header (line 1)."), "{o}");
        assert!(o.contains("1 rows longer than 1 MB, their fields not counted (first at line 2)."), "{o}");
        assert!(!o.contains("A quote opened"), "{o}");
        assert!(o.contains("1 lines are longer than 1 MB: only their first 1 MB is read."), "{o}");
    }

    #[test]
    fn json_lines_past_a_line_s_limit_are_records_and_cut_ones_are_said() {
        let long = format!("{{\"level\":\"info\",\"msg\":\"{}\"}}", "m".repeat(64 * 1024));
        let huge = format!("{{\"level\":\"info\",\"msg\":\"{}\"}}", "m".repeat(2 * 1024 * 1024));
        let o = outline_of("events.jsonl", &format!("{{\"level\":\"error\"}}\n{long}\n{huge}\n"));
        assert!(
            o.contains("JSON lines: 2 records, 1 lines over 1 MB not read (first at line 3).\nKeys (records holding each): level 2, msg 1."),
            "{o}"
        );
    }

    #[test]
    fn a_long_line_cut_through_a_character_is_still_utf8_and_a_nul_is_said() {
        let mut log = format!("INFO {}\n", "€".repeat(1024 * 1024));
        log.push_str(&"INFO fine\n".repeat(1000));
        log.push_str("INFO a\0b\n");
        let o = outline_of("wide.log", &log);
        assert!(!o.contains("not UTF-8"), "{o}");
        assert!(o.contains("1 lines hold a NUL byte: it may not be text."), "{o}");
    }

    #[test]
    fn an_outline_past_the_result_is_cut_between_lines() {
        let mut log = String::new();
        for i in 0..5000 {
            log.push_str(&format!("ERROR kind{} {}\n", "x".repeat(i % 40), i));
        }
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.log");
        std::fs::write(&p, log).expect("write");
        let o = outline(&p, "a.log", 1_000, std::time::Duration::from_secs(30)).expect("outline");
        assert!(o.chars().count() <= 1_000 && o.ends_with("… (the outline is cut here, at the result's size)"), "{o}");
    }
}
