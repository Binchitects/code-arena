//! Jupyter notebooks (`.ipynb`) for the agent: what `read_file` shows of one (its cells, not its JSON), the
//! `notebook_edit` tool that changes one cell, and why a write that would break one is refused.
//!
//! A notebook is not read into a tree and written again: a scanner finds where its cells and their members are in the
//! text, and an edit writes only the touched cell, in the file's own indentation and line endings. Every other byte
//! stays, also what a JSON library would refuse or write another way (`NaN`, which Python writes, and escapes).

use std::ops::Range;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::files::{self, Before, Changed, Moves};
use crate::stamps::{self, Read};
use crate::{Context, Kind, Output, Tool, Touched, arg_str, arg_u64};

/// The tool's name.
pub const NAME: &str = "notebook_edit";
/// What a read of a notebook's cells begins with.
pub const VIEW: &str = "Notebook of ";
/// The deepest nesting read, as serde_json's.
const DEEPEST: usize = 128;
/// What is shown of a cell's outputs, in characters.
const OUTPUT_CHARS: usize = 800;
/// What is said of a cell's first line in an error.
const BEGINNING: usize = 80;
/// The characters `first` is compared by at least, where the cell has as many.
const FIRST_CHARS: usize = 8;

/// Whether a path is a notebook's.
pub fn is_notebook(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".ipynb")
}

/// Whether a file is a notebook by its name and its text.
pub(crate) fn is_one(path: &str, text: &str) -> bool {
    is_notebook(path) && Book::read(text).is_ok()
}

type Span = Range<usize>;

/// A JSON text's places, as Python writes and reads it: `NaN` and `Infinity` are numbers too.
struct Scan<'a> {
    text: &'a str,
}

impl Scan<'_> {
    fn at(&self, i: usize) -> Option<u8> {
        self.text.as_bytes().get(i).copied()
    }

    fn space(&self, mut i: usize) -> usize {
        while matches!(self.at(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            i += 1;
        }
        i
    }

    fn wrong<T>(&self, i: usize, what: &str) -> Result<T, String> {
        let before = self.text.as_bytes().get(..i).unwrap_or(self.text.as_bytes());
        let line = before.iter().filter(|b| **b == b'\n').count() + 1;
        Err(format!("line {line}: {what}"))
    }

    /// The end of the string that begins at `i`.
    fn string(&self, i: usize) -> Result<usize, String> {
        if self.at(i) != Some(b'"') {
            return self.wrong(i, "a string is missing");
        }
        let mut i = i + 1;
        loop {
            match self.at(i) {
                None => return self.wrong(i, "a string does not end"),
                Some(b'"') => return Ok(i + 1),
                Some(b'\\') => match self.at(i + 1) {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => i += 2,
                    Some(b'u') if (2..6).all(|n| self.at(i + n).is_some_and(|b| b.is_ascii_hexdigit())) => i += 6,
                    _ => return self.wrong(i, "a \\ in a string is not an escape of JSON"),
                },
                Some(b) if b < 0x20 => return self.wrong(i, "a line break or control character in a string"),
                Some(_) => i += 1,
            }
        }
    }

    fn number(&self, i: usize) -> Result<usize, String> {
        let digits = |mut i: usize| {
            while self.at(i).is_some_and(|b| b.is_ascii_digit()) {
                i += 1;
            }
            i
        };
        let start = if self.at(i) == Some(b'-') { i + 1 } else { i };
        let mut end = digits(start);
        if end == start || (self.at(start) == Some(b'0') && end > start + 1) {
            return self.wrong(i, "a value is missing");
        }
        if self.at(end) == Some(b'.') {
            let more = digits(end + 1);
            if more == end + 1 {
                return self.wrong(i, "a number is cut off");
            }
            end = more;
        }
        if matches!(self.at(end), Some(b'e' | b'E')) {
            let from = if matches!(self.at(end + 1), Some(b'+' | b'-')) { end + 2 } else { end + 1 };
            let more = digits(from);
            if more == from {
                return self.wrong(i, "a number is cut off");
            }
            end = more;
        }
        Ok(end)
    }

    /// The end of the value that begins at `i`.
    fn value(&self, i: usize, depth: usize) -> Result<usize, String> {
        if depth > DEEPEST {
            return self.wrong(i, "nested too deep");
        }
        match self.at(i) {
            Some(b'"') => self.string(i),
            Some(b'{') => self.members(i, depth, |_, _| {}),
            Some(b'[') => self.items(i, depth, |_| {}),
            _ => {
                let rest = &self.text.as_bytes()[i.min(self.text.len())..];
                let words: [&[u8]; 6] = [b"true", b"false", b"null", b"NaN", b"Infinity", b"-Infinity"];
                match words.iter().find(|w| rest.starts_with(w)) {
                    Some(w) => Ok(i + w.len()),
                    None => self.number(i),
                }
            }
        }
    }

    /// The end of the object that begins at `i`, each member given as its key's and its value's place.
    fn members(&self, i: usize, depth: usize, mut each: impl FnMut(Span, Span)) -> Result<usize, String> {
        if self.at(i) != Some(b'{') {
            return self.wrong(i, "an object is missing");
        }
        let mut i = self.space(i + 1);
        if self.at(i) == Some(b'}') {
            return Ok(i + 1);
        }
        loop {
            let key = i..self.string(i)?;
            i = self.space(key.end);
            if self.at(i) != Some(b':') {
                return self.wrong(i, "a : is missing");
            }
            i = self.space(i + 1);
            let value = i..self.value(i, depth + 1)?;
            i = self.space(value.end);
            each(key, value);
            match self.at(i) {
                Some(b',') => i = self.space(i + 1),
                Some(b'}') => return Ok(i + 1),
                _ => return self.wrong(i, "a , or } is missing"),
            }
        }
    }

    /// The end of the list that begins at `i`, each of its items given as its place.
    fn items(&self, i: usize, depth: usize, mut each: impl FnMut(Span)) -> Result<usize, String> {
        if self.at(i) != Some(b'[') {
            return self.wrong(i, "a list is missing");
        }
        let mut i = self.space(i + 1);
        if self.at(i) == Some(b']') {
            return Ok(i + 1);
        }
        loop {
            let item = i..self.value(i, depth + 1)?;
            i = self.space(item.end);
            each(item);
            match self.at(i) {
                Some(b',') => i = self.space(i + 1),
                Some(b']') => return Ok(i + 1),
                _ => return self.wrong(i, "a , or ] is missing"),
            }
        }
    }

    fn object(&self, at: &Span) -> Result<Vec<Member>, String> {
        let mut all = Vec::new();
        self.members(at.start, 0, |key, value| all.push(Member { name: self.unquoted(&key), key, value }))?;
        Ok(all)
    }

    fn list(&self, at: &Span) -> Result<Vec<Span>, String> {
        let mut all = Vec::new();
        self.items(at.start, 0, |s| all.push(s))?;
        Ok(all)
    }

    /// A string's text. Half a pair of surrogates, which Python lets through, is a `\u{fffd}`.
    fn unquoted(&self, at: &Span) -> String {
        let raw = &self.text[at.clone()];
        if let Ok(s) = serde_json::from_str(raw) {
            return s;
        }
        let units = |s: &str| u16::from_str_radix(s, 16).unwrap_or(0xfffd);
        let mut wide: Vec<u16> = Vec::new();
        let mut chars = raw[1..raw.len() - 1].chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                wide.extend(c.encode_utf16(&mut [0; 2]).iter());
                continue;
            }
            match chars.next() {
                Some('u') => wide.push(units(&chars.by_ref().take(4).collect::<String>())),
                Some('n') => wide.push(10),
                Some('t') => wide.push(9),
                Some('r') => wide.push(13),
                Some('b') => wide.push(8),
                Some('f') => wide.push(12),
                Some(c) => wide.extend(c.encode_utf16(&mut [0; 2]).iter()),
                None => {}
            }
        }
        String::from_utf16_lossy(&wide)
    }

    /// nbformat's multi-line text: a string, or a list of them.
    fn lines(&self, at: &Span) -> Option<String> {
        match self.at(at.start)? {
            b'"' => Some(self.unquoted(at)),
            b'[' => {
                let parts = self.list(at).ok()?;
                parts.iter().map(|p| (self.at(p.start) == Some(b'"')).then(|| self.unquoted(p))).collect()
            }
            _ => None,
        }
    }

    fn is(&self, at: &Span, first: u8) -> bool {
        self.at(at.start) == Some(first)
    }
}

struct Member {
    name: String,
    key: Span,
    value: Span,
}

/// The last member of a name: the one JSON's readers take.
fn member<'a>(all: &'a [Member], name: &str) -> Option<&'a Member> {
    all.iter().rev().find(|m| m.name == name)
}

/// A cell, and where it is in the file.
struct Cell {
    at: Span,
    members: Vec<Member>,
    kind: String,
    id: Option<String>,
    source: String,
}

/// A notebook's text with its cells found.
struct Book<'a> {
    scan: Scan<'a>,
    top: Vec<Member>,
    /// The list of the cells, its brackets included.
    list: Span,
    cells: Vec<Cell>,
    minor: u64,
}

const KINDS: [&str; 3] = ["code", "markdown", "raw"];

impl<'a> Book<'a> {
    /// The notebook a text is, or why it is not one of nbformat 4.
    fn read(text: &'a str) -> Result<Book<'a>, String> {
        let scan = Scan { text };
        let start = scan.space(0);
        let end = scan.value(start, 0)?;
        if scan.space(end) != text.len() {
            return scan.wrong(scan.space(end), "there is more after the notebook's end");
        }
        if scan.at(start) != Some(b'{') {
            return Err("it is not a JSON object".into());
        }
        let top = scan.object(&(start..end))?;
        let number = |name: &str| member(&top, name).and_then(|m| text[m.value.clone()].parse::<u64>().ok());
        match number("nbformat") {
            Some(4) => {}
            Some(n) => return Err(format!("it is nbformat {n}, not 4")),
            None => return Err("it says no nbformat".into()),
        }
        let minor = number("nbformat_minor").unwrap_or(0);
        if member(&top, "metadata").is_some_and(|m| !scan.is(&m.value, b'{')) {
            return Err("its metadata is not an object".into());
        }
        let Some(list) = member(&top, "cells").map(|m| m.value.clone()).filter(|v| scan.is(v, b'[')) else {
            return Err("it has no list of cells".into());
        };
        let mut cells = Vec::new();
        for (i, at) in scan.list(&list)?.into_iter().enumerate() {
            cells.push(scan.cell(at).map_err(|why| format!("cell {}: {why}", i + 1))?);
        }
        Ok(Book { scan, top, list, cells, minor })
    }

    /// What a notebook program would miss in it: asked only of what a write leaves, never of a file as it is.
    fn lacks(&self) -> Option<String> {
        if member(&self.top, "metadata").is_none() {
            return Some("it has no metadata".into());
        }
        self.cells.iter().enumerate().find_map(|(i, c)| {
            let names: &[&str] =
                if c.kind == "code" { &["metadata", "outputs", "execution_count"] } else { &["metadata"] };
            let gone = names.iter().find(|n| member(&c.members, n).is_none())?;
            Some(format!("cell {}: it has no {gone}", i + 1))
        })
    }

    fn language(&self) -> Option<String> {
        let within = |at: &Span, name: &str| {
            let all = self.scan.is(at, b'{').then(|| self.scan.object(at).ok())??;
            member(&all, name).map(|m| m.value.clone())
        };
        let meta = &member(&self.top, "metadata")?.value;
        let at = within(meta, "language_info")
            .and_then(|l| within(&l, "name"))
            .or_else(|| within(meta, "kernelspec").and_then(|k| within(&k, "language")))?;
        self.scan.is(&at, b'"').then(|| self.scan.unquoted(&at))
    }

    /// The cell a call names: by its id, else by its number from 1; and whether it was by number.
    fn named(&self, cell: &Value) -> Result<(usize, bool), String> {
        let said = match cell {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => return Err("cell is missing: give its id, or its number as read_file shows it".into()),
        };
        if cell.is_string() {
            let mut like = self.cells.iter().enumerate().filter(|(_, c)| c.id.as_deref() == Some(said.as_str()));
            match (like.next(), like.next()) {
                (Some((i, _)), None) => return Ok((i, false)),
                (Some(_), Some(_)) => {
                    return Err(format!("the id {said:?} is of several cells: give the number and first"));
                }
                _ => {}
            }
        }
        match said.parse::<usize>() {
            Ok(n) if (1..=self.cells.len()).contains(&n) => Ok((n - 1, true)),
            Ok(n) => Err(format!("there is no cell {n}: the notebook has {}", self.cells.len())),
            Err(_) => Err(format!("no cell has the id {said:?}: read_file shows the cells")),
        }
    }
}

impl Scan<'_> {
    fn cell(&self, at: Span) -> Result<Cell, String> {
        if !self.is(&at, b'{') {
            return Err("it is not an object".into());
        }
        let members = self.object(&at)?;
        let text = |name: &str| {
            let v = &member(&members, name)?.value;
            self.is(v, b'"').then(|| self.unquoted(v))
        };
        let kind = text("cell_type").filter(|k| KINDS.contains(&k.as_str()));
        let kind = kind.ok_or("its cell_type is not code, markdown or raw")?;
        let id = text("id");
        let source = member(&members, "source").and_then(|m| self.lines(&m.value));
        let source = source.ok_or("its source is not text (a string, or a list of strings)")?;
        if member(&members, "outputs").is_some_and(|m| !self.is(&m.value, b'[')) {
            return Err("its outputs are not a list".into());
        }
        if member(&members, "metadata").is_some_and(|m| !self.is(&m.value, b'{')) {
            return Err("its metadata is not an object".into());
        }
        Ok(Cell { at, members, kind, id, source })
    }
}

/// Why a write of `after` over `before` is refused: `before` was a whole notebook and `after` is none. A file that
/// was not one (a new one, one written in parts, one broken already) may be written: that is how one is mended.
pub(crate) fn broken(shown: &str, before: &str, after: &str) -> Option<String> {
    if !is_notebook(shown) || before == after {
        return None;
    }
    if !Book::read(before).is_ok_and(|b| b.lacks().is_none()) {
        return None;
    }
    let why = not_whole(after)?;
    Some(format!(
        "{shown} would no longer be a notebook ({why}): nothing was written. {NAME} changes, adds and deletes cells by their id or number as read_file shows them, and keeps the file whole."
    ))
}

fn not_whole(text: &str) -> Option<String> {
    match Book::read(text) {
        Ok(b) => b.lacks(),
        Err(why) => Some(why),
    }
}

/// What a write that made or left a file that is no notebook says.
pub(crate) fn not_yet(shown: &str, after: &str) -> Option<String> {
    let why = is_notebook(shown).then(|| not_whole(after))??;
    Some(format!("It is not a whole notebook of nbformat 4: {why}."))
}

fn head_cut(s: &str, most: usize) -> String {
    let n = s.chars().count();
    if n <= most {
        return s.to_string();
    }
    let (start, end) = (most * 2 / 3, most / 3);
    let first: String = s.chars().take(start).collect();
    let last: String = s.chars().skip(n - end).collect();
    format!("{first}\n… {} characters left out …\n{last}", n - start - end)
}

fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// Text without its terminal colours.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            chars.by_ref().find(|c| ('\u{40}'..='\u{7e}').contains(c));
        }
    }
    out
}

impl Book<'_> {
    /// A cell's outputs as they are shown: their text, and what else there is by its type and size.
    fn outputs(&self, c: &Cell) -> String {
        let Some(list) = member(&c.members, "outputs").and_then(|m| self.scan.list(&m.value).ok()) else {
            return String::new();
        };
        let mut said: Vec<String> = Vec::new();
        for at in list.iter().filter(|a| self.scan.is(a, b'{')) {
            let Ok(all) = self.scan.object(at) else { continue };
            let text = |name: &str| member(&all, name).and_then(|m| self.scan.lines(&m.value));
            if let Some(t) = text("text") {
                said.push(t);
            } else if let Some(name) = text("ename") {
                said.push(format!("{name}: {}", text("evalue").unwrap_or_default()));
            } else if let Some(data) = member(&all, "data").filter(|m| self.scan.is(&m.value, b'{')) {
                let kinds = self.scan.object(&data.value).unwrap_or_default();
                if let Some(t) = member(&kinds, "text/plain").and_then(|m| self.scan.lines(&m.value)) {
                    said.push(t);
                }
                let others = kinds.iter().filter(|m| m.name != "text/plain");
                let named: Vec<String> = others
                    .map(|m| {
                        let raw = m.value.len();
                        let picture = m.name.starts_with("image/") && !m.name.contains("svg");
                        format!("{} ({})", m.name, size(if picture { raw / 4 * 3 } else { raw }))
                    })
                    .collect();
                if !named.is_empty() {
                    said.push(format!("[{}]", named.join(", ")));
                }
            }
        }
        let all: Vec<String> = said.iter().map(|s| plain(s.trim_end())).filter(|s| !s.is_empty()).collect();
        head_cut(&all.join("\n"), OUTPUT_CHARS)
    }

    fn shown(&self, i: usize, room: usize) -> String {
        let c = &self.cells[i];
        let id = c.id.as_ref().map(|id| format!(", id {id}")).unwrap_or_default();
        let count = member(&c.members, "execution_count").map(|m| &self.scan.text[m.value.clone()]);
        let run = count.filter(|n| *n != "null").map(|n| format!(", run {n}")).unwrap_or_default();
        let mut out = format!("\n--- cell {} ({}{id}{run})\n", i + 1, c.kind);
        let n = c.source.chars().count();
        if n > room {
            out.extend(c.source.chars().take(room));
            out.push_str(&format!(
                "\n… the cell is cut here: it has {n} characters. Do not replace it from this; grep finds its other lines and edit_file changes a part."
            ));
        } else {
            out.push_str(&c.source);
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let outputs = self.outputs(c);
        if !outputs.is_empty() {
            out.push_str("--- output\n");
            out.push_str(&outputs);
            out.push('\n');
        }
        out
    }
}

/// What a read of a notebook shows, and the sources of the cells in it, each with whether it is shown whole.
pub(crate) struct View {
    pub text: String,
    pub sources: Vec<(String, bool)>,
}

/// What read_file gives of a notebook: its cells from `offset` on, as many as fit. None: the text is no notebook.
pub(crate) fn view(text: &str, args: &Value, most: usize) -> Option<Result<View, String>> {
    let mut book = Book::read(text).ok()?;
    let total = book.cells.len();
    let given = |k: &str| args.get(k).is_some_and(|v| !v.is_null());
    if [given("offset"), given("tail"), given("around")].iter().filter(|g| **g).count() > 1 {
        return Some(Err("give one of offset, tail and around".into()));
    }
    let number = |k: &str| arg_u64(args, k).map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let limit = number("limit").map_or(usize::MAX, |l| l.max(1));
    let (first, limit) = match (number("tail"), number("around")) {
        (Some(n), _) => (total.saturating_sub(n.max(1)) + 1, usize::MAX),
        // The cell and those beside it.
        (_, Some(n)) => {
            let limit = if limit == usize::MAX { 3 } else { limit };
            (n.max(1).saturating_sub(limit / 2).max(1), limit)
        }
        _ => (number("offset").unwrap_or(1).max(1), limit),
    };
    let asked = number("around").unwrap_or(first).max(first);
    if asked > total.max(1) {
        return Some(Err(format!(
            "the notebook has {total} cells: cell {asked} is past its end (offset counts cells)"
        )));
    }
    let language = book.language().map(|l| format!(", {l}")).unwrap_or_default();
    let plural = if total == 1 { "cell" } else { "cells" };
    let mut out = format!(
        "{VIEW}{total} {plural} (nbformat 4.{}{language}). offset and limit count cells; {NAME} changes one, by its id or number.\n",
        book.minor
    );
    let end = (first - 1).saturating_add(limit).min(total);
    let mut used = out.chars().count();
    let mut last = first - 1;
    // Room for the line that says where to read on, and for a cell's own line.
    let room = most.saturating_sub(used + 200).saturating_sub(OUTPUT_CHARS + 400);
    for i in first - 1..end {
        let cell = book.shown(i, room);
        let n = cell.chars().count();
        if i + 1 > first && used + n + 200 > most {
            break;
        }
        used += n;
        out.push_str(&cell);
        last = i + 1;
    }
    if last < total {
        out.push_str(&format!("\n… cells {first}-{last} of {total} shown; read on with offset {}.", last + 1));
    }
    let whole = |s: String| {
        let whole = s.chars().count() <= room;
        (s, whole)
    };
    let sources = book.cells.drain(first - 1..last).map(|c| whole(c.source)).collect();
    Some(Ok(View { text: out, sources }))
}

/// How a file's JSON is laid out.
struct Style {
    /// One level's spaces; none for a file on one line.
    unit: Option<String>,
    eol: &'static str,
    /// Between a key and its value, and between two items on one line.
    colon: String,
    comma: String,
}

impl Style {
    fn of(book: &Book<'_>) -> Style {
        let text = book.scan.text;
        let all = &book.top;
        let start = book.scan.space(0) + 1;
        let first = all.first().map_or("", |m| &text[start..m.key.start]);
        let unit = first.rfind('\n').map(|n| first[n + 1..].to_string());
        let colon = all.first().map_or(": ", |m| &text[m.key.end..m.value.start]);
        let comma = all.windows(2).map(|w| &text[w[0].value.end..w[1].key.start]).next().unwrap_or(", ");
        let one_line = |s: &str, or: &str| if s.contains(['\n', '\r']) { or.to_string() } else { s.to_string() };
        Style {
            unit,
            eol: if first.contains("\r\n") { "\r\n" } else { "\n" },
            colon: one_line(colon, ": "),
            comma: one_line(comma, ", "),
        }
    }

    /// A list or an object of these items, laid out as at `depth` levels in.
    fn block(&self, open: char, items: &[String], close: char, depth: usize) -> String {
        if items.is_empty() {
            return format!("{open}{close}");
        }
        let Some(unit) = &self.unit else { return format!("{open}{}{close}", items.join(&self.comma)) };
        let (pad, inner) = (unit.repeat(depth), unit.repeat(depth + 1));
        let eol = self.eol;
        format!("{open}{eol}{inner}{}{eol}{pad}{close}", items.join(&format!(",{eol}{inner}")))
    }

    fn source(&self, source: &str, depth: usize) -> String {
        let lines: Vec<String> = source.split_inclusive('\n').map(quoted).collect();
        self.block('[', &lines, ']', depth)
    }

    fn cell(&self, members: &[(String, String)]) -> String {
        let items: Vec<String> = members.iter().map(|(k, v)| format!("{}{}{v}", quoted(k), self.colon)).collect();
        self.block('{', &items, '}', 2)
    }
}

fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

/// An id no cell of the notebook has: 8 hexadecimal digits, as Jupyter makes them.
fn new_id(book: &Book<'_>) -> String {
    use std::hash::{BuildHasher, Hasher};
    loop {
        let id = format!("{:08x}", std::collections::hash_map::RandomState::new().build_hasher().finish() as u32);
        if !book.cells.iter().any(|c| c.id.as_deref() == Some(id.as_str())) {
            return id;
        }
    }
}

/// One change of a notebook, worked out.
#[derive(Debug)]
struct Made {
    /// What takes the place of these bytes of the file.
    at: Span,
    new: String,
    /// What is said of it, before it is made and after.
    will: String,
    did: String,
    /// The cell's source before and after, for the question and the hooks.
    old_source: String,
    new_source: String,
    /// The change is what the file has already.
    same: bool,
}

/// Whether `first` is how the source begins: its opening text, spaces at its ends aside.
fn begins(source: &str, first: &str) -> bool {
    let (source, first) = (source.trim_start(), first.trim());
    let least = source.trim_end().chars().count().min(FIRST_CHARS);
    source.starts_with(first) && first.chars().count() >= least
}

fn beginning(source: &str) -> String {
    let line = source.trim_start().lines().next().unwrap_or_default();
    if line.is_empty() {
        "it is empty".into()
    } else {
        format!("it begins {:?}", line.chars().take(BEGINNING).collect::<String>())
    }
}

/// The text of a call's `source`: a string, or the list of lines a notebook's file has.
pub(crate) fn source_of(args: &Value) -> String {
    match args.get("source") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// What a call would do to the notebook `text`, or why it cannot. `known`: what the model knows of a cell with this
/// source. One it does not know was changed since it was read, by the person or a program, or never read.
fn work(text: &str, args: &Value, known: impl Fn(&str) -> Read) -> Result<Made, String> {
    let book = Book::read(text).map_err(|why| format!("it is not a notebook this tool changes: {why}"))?;
    let given = |k: &str| args.get(k).filter(|v| !v.is_null());
    let words = |k: &str| match given(k) {
        None => Ok(None),
        // A list of lines, as the file has them.
        Some(Value::Array(a)) if a.iter().all(Value::is_string) => {
            Ok(Some(a.iter().filter_map(Value::as_str).collect::<String>().replace("\r\n", "\n")))
        }
        Some(Value::String(s)) => Ok(Some(s.replace("\r\n", "\n"))),
        Some(_) => Err(format!("{k} is text")),
    };
    let kind = match words("kind")?.as_deref() {
        None => None,
        Some("md") => Some("markdown"),
        Some(k) => Some(*KINDS.iter().find(|x| **x == k).ok_or("kind is code, markdown or raw")?),
    };
    let style = Style::of(&book);
    let action = words("action")?.unwrap_or_else(|| "replace".into());
    if action == "insert" {
        return insert(&book, &style, given("cell"), kind.unwrap_or("code"), words("source")?);
    }
    let (i, by_number) = book.named(given("cell").unwrap_or(&Value::Null))?;
    let c = &book.cells[i];
    let n = i + 1;
    match words("first")? {
        Some(f) if !begins(&c.source, &f) => {
            return Err(format!(
                "cell {n} does not begin with first ({}): read_file shows the cells",
                beginning(&c.source)
            ));
        }
        None if by_number && !c.source.trim().is_empty() => {
            return Err(format!(
                "cell {n} is named by its number: give first too, how its source begins ({FIRST_CHARS} characters or more), or its id"
            ));
        }
        _ => {}
    }
    if !c.source.trim().is_empty() {
        match known(&c.source) {
            Read::Whole => {}
            // One too long for a read is taken away as asked, or made another kind, but not written over half seen.
            Read::Part if action == "replace" && given("source").is_some() => {
                return Err(format!(
                    "cell {n} is too long to be shown whole, and what you did not see of it would be lost: grep finds its other lines, and edit_file changes a part"
                ));
            }
            Read::Part => {}
            Read::No | Read::Changed => {
                return Err(format!(
                    "cell {n} is not one you were shown as it is now: it changed since you read it, or you did not. read_file it first (offset {n}, limit 1)"
                ));
            }
        }
    }
    let left = book.cells.len();
    match action.as_str() {
        "delete" => {
            let (at, new) = if left == 1 {
                (book.list.clone(), "[]".to_string())
            } else if n < left {
                (c.at.start..book.cells[i + 1].at.start, String::new())
            } else {
                (book.cells[i - 1].at.end..c.at.end, String::new())
            };
            Ok(Made {
                at,
                new,
                will: format!("deletes cell {n}, {}", c.kind),
                did: format!("deleted cell {n}; the notebook has {} now", left - 1),
                old_source: c.source.clone(),
                new_source: String::new(),
                same: false,
            })
        }
        "replace" => {
            let source = words("source")?;
            if source.is_none() && kind.is_none() {
                return Err("source is missing: the cell's whole new text".into());
            }
            let kind = kind.unwrap_or(&c.kind);
            let source = source.unwrap_or_else(|| c.source.clone());
            let same = source == c.source && kind == c.kind;
            // A cell on one line in a file that is not stays on one line.
            let whole = &text[c.at.start..c.members.first().map_or(c.at.end, |m| m.key.start)];
            let style = if whole.contains('\n') { style } else { Style { unit: None, ..style } };
            let new = replaced(&book, &style, c, kind, &source);
            let cleared = c.kind == "code" && (!book.outputs(c).is_empty() || kind != "code");
            let turned = if kind == c.kind { String::new() } else { format!(", {kind} now") };
            let end = if cleared { "; its outputs are cleared" } else { "" };
            Ok(Made {
                at: c.at.clone(),
                new,
                will: format!("replaces cell {n}, {}{turned}", c.kind),
                did: format!("replaced cell {n}{turned}{end}"),
                old_source: c.source.clone(),
                new_source: source,
                same,
            })
        }
        other => Err(format!("action is replace, insert or delete, not {other:?}")),
    }
}

/// The cell written again with another source and kind: its other members are as they were, to the byte, but for a
/// code cell's outputs and count, which are of the old source.
fn replaced(book: &Book<'_>, style: &Style, c: &Cell, kind: &str, source: &str) -> String {
    let text = book.scan.text;
    let mut members: Vec<(String, String)> = Vec::new();
    for m in &c.members {
        let value = match m.name.as_str() {
            "cell_type" => quoted(kind),
            "source" if source == c.source => text[m.value.clone()].to_string(),
            "source" if book.scan.is(&m.value, b'"') => quoted(source),
            "source" => style.source(source, 3),
            "outputs" | "execution_count" if kind != "code" => continue,
            // A code cell has none.
            "attachments" if kind == "code" => continue,
            "outputs" => "[]".into(),
            "execution_count" => "null".into(),
            _ => text[m.value.clone()].to_string(),
        };
        members.push((m.name.clone(), value));
    }
    let sorted = c.members.windows(2).all(|w| w[0].name <= w[1].name);
    if kind == "code" {
        for (k, v) in [("execution_count", "null"), ("outputs", "[]")] {
            if !members.iter().any(|(n, _)| n == k) {
                members.push((k.into(), v.into()));
            }
        }
        if sorted {
            members.sort_by(|a, b| a.0.cmp(&b.0));
        }
    }
    style.cell(&members)
}

/// A new cell after the one named (0: before the first; none named: at the end).
fn insert(
    book: &Book<'_>,
    style: &Style,
    after: Option<&Value>,
    kind: &str,
    source: Option<String>,
) -> Result<Made, String> {
    let left = book.cells.len();
    let place = match after {
        None => left,
        Some(v) if v.as_u64() == Some(0) || v.as_str().is_some_and(|s| s.trim() == "0") => 0,
        Some(v) => book.named(v)?.0 + 1,
    };
    let source = source.ok_or("source is missing: the new cell's text")?;
    let mut members: Vec<(String, String)> = vec![("cell_type".into(), quoted(kind))];
    if kind == "code" {
        members.push(("execution_count".into(), "null".into()));
    }
    let mut named = String::new();
    if book.minor >= 5 {
        let id = new_id(book);
        named = format!(" (id {id})");
        members.push(("id".into(), quoted(&id)));
    }
    members.push(("metadata".into(), "{}".into()));
    if kind == "code" {
        members.push(("outputs".into(), "[]".into()));
    }
    members.push(("source".into(), style.source(&source, 3)));
    let cell = style.cell(&members);
    let between = match &style.unit {
        Some(u) => format!(",{}{}", style.eol, u.repeat(2)),
        None => style.comma.clone(),
    };
    let (at, new) = if left == 0 {
        (book.list.clone(), style.block('[', &[cell], ']', 1))
    } else if place < left {
        let at = book.cells[place].at.start;
        (at..at, format!("{cell}{between}"))
    } else {
        let at = book.cells[left - 1].at.end;
        (at..at, format!("{between}{cell}"))
    };
    let n = place + 1;
    Ok(Made {
        at,
        new,
        will: format!("adds a {kind} cell as cell {n}"),
        did: format!("added cell {n}{named}, {kind}; the notebook has {} now", left + 1),
        old_source: String::new(),
        new_source: source,
        same: false,
    })
}

pub struct NotebookEdit;

/// The file a call names, read, or why it is not changed.
fn load(args: &Value, ctx: &Context) -> Result<(String, std::path::PathBuf, String, crate::text::Encoding), Output> {
    let shown = arg_str(args, "path")?.to_string();
    if !is_notebook(&shown) {
        return Err(Output::error(format!("{shown} is not a notebook (.ipynb): edit_file changes it")));
    }
    let real = ctx.workspace.resolve(&shown).map_err(|e| Output::error(e.to_string()))?;
    if files::in_git_folder(&real) {
        return Err(files::git_folder_refused(&shown));
    }
    if !real.exists() {
        return Err(Output::error(format!(
            "{shown} is not there: write_file makes it, with {{\"cells\": [], \"metadata\": {{}}, \"nbformat\": 4, \"nbformat_minor\": 5}}, then insert cells"
        )));
    }
    if let Some(o) = files::too_big_to_load(&real, &shown) {
        return Err(o);
    }
    let (text, enc) = files::read_text(&real, &shown)?;
    Ok((shown, real, text, enc))
}

#[async_trait::async_trait]
impl Tool for NotebookEdit {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Changes one cell of a Jupyter notebook (.ipynb) and keeps the rest of the file as it is: replace a cell's whole source, insert a cell after one, or delete one. Name the cell as read_file shows it: by its id, or by its number with first. A changed code cell loses its outputs; nothing is run.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": files::path_schema(),
                    "action": {"type": "string", "enum": ["replace", "insert", "delete"]},
                    "cell": {"type": "string", "description": "The cell's id, or its number from 1. insert: the new cell comes after it (0: at the start; left out: at the end)."},
                    "first": {"type": "string", "description": "How the cell's source begins now (8 characters or more): needed with a number to replace or delete."},
                    "kind": {"type": "string", "enum": KINDS, "description": "Of a new cell (code), or to change the cell's."},
                    "source": {"type": "string", "description": "The cell's whole new text, as it reads (not JSON)."}
                },
                "required": ["path", "action"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Edit
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    /// Its file, held to the rules of `edit_file` and `write_file` too, with what becomes of it.
    async fn touches(&self, args: &Value, ctx: &Context) -> Option<Vec<Touched>> {
        let real = ctx.workspace.resolve(args.get("path")?.as_str()?).ok()?;
        let known = |source: &str| ctx.reads.cell_known(&real, source);
        let made = load(args, ctx).ok().and_then(|(_, _, text, _)| {
            let made = work(&text, args, known).ok()?;
            let after = format!("{}{}{}", &text[..made.at.start], made.new, &text[made.at.end..]);
            Some((made.will, text, after))
        });
        Some(vec![match made {
            Some((will, before, after)) => {
                Touched { before: Some(before.into()), after: Some(after.into()), ..Touched::new(real, will) }
            }
            None => Touched::new(real, "a cell"),
        }])
    }
    /// The cell's source as it is (`old_string`) and as it will be (`new_string`), for the question and the hooks.
    fn placed(&self, args: Value, ctx: &Context) -> Result<Value, String> {
        let (shown, real, text, _) = load(&args, ctx).map_err(|o| o.text)?;
        let known = |source: &str| ctx.reads.cell_known(&real, source);
        let made = work(&text, &args, known).map_err(|why| format!("{shown}: {why}. Nothing was changed."))?;
        let mut args = args;
        if let Some(o) = args.as_object_mut() {
            o.insert("old_string".into(), json!(made.old_source));
            o.insert("new_string".into(), json!(made.new_source));
        }
        Ok(args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        if let Some(why) = crate::secrets::edit_refused(NAME, &args, ctx) {
            return Output::error(why);
        }
        let (shown, real, text, enc) = match load(&args, ctx) {
            Ok(l) => l,
            Err(o) => return o,
        };
        let made = match work(&text, &args, |source| ctx.reads.cell_known(&real, source)) {
            Ok(m) => m,
            Err(why) => return Output::error(format!("{shown}: {why}. Nothing was changed.")),
        };
        // What was asked about is what is changed.
        if args.get("old_string").and_then(Value::as_str).is_some_and(|old| old != made.old_source) {
            return Output::error(format!(
                "{shown}: the cell changed meanwhile: read_file it again. Nothing was changed."
            ));
        }
        if made.same {
            return Output::ok(format!("{shown} has that already: nothing was changed."));
        }
        let cut = [(made.at.start, made.at.end, made.new.as_str())];
        let changed = Changed {
            text: format!("{}{}{}", &text[..made.at.start], made.new, &text[made.at.end..]),
            said: made.did,
            splices: stamps::splices(&text, &cut),
        };
        // No tag of the file's lines: they are not what a read of it shows.
        let ctx = Context { line_edits: false, ..ctx.clone() };
        let before = Before { shown: &shown, real: &real, text: &text, enc };
        let o = files::write_edit(&ctx, before, changed, Moves::Own, true).await;
        // Its kind alone changed: what the model knows of its text is what it knew.
        if !o.is_error && args.get("source").is_some_and(|s| !s.is_null()) {
            ctx.reads.knows_cells(&real, [(made.new_source.as_str(), true)]);
        }
        o
    }
}

#[cfg(test)]
mod tests;
