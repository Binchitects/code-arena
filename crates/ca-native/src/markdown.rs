//! Markdown as an answer is written in it, read into the blocks the Agent view draws: paragraphs, headings, list
//! items (task boxes too), quotes and GitHub's callouts (`> [!NOTE]`) with whatever blocks they hold, fenced code,
//! GitHub's tables and rules (code and tables under a list's item too), notes (`[^1]: …`) and link definitions
//! (`[a]: https://…`), their text with its bold, italic, struck, code and link runs (and where each link leads). An
//! answer comes a piece at a time, so every beginning of a text reads well: a fence not closed yet is code to the
//! end, and a mark not closed yet is the mark itself.
//!
//! The blocks stay one flat list, each by its place (what streams, windows, anchors and picks go by): a block inside
//! a quote or under an item is [`Block::Within`] it. A reference (`[words][label]`, `[label]`, `[^note]`) is kept as
//! written, with where its marks are ([`Cited`]); it becomes a link only where it is drawn, once the text defines its
//! label ([`definitions`], [`resolve`]), so a definition written after it changes no block read before.

use std::ops::Range;

/// How a run of text is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
    /// Struck through (`~~…~~`).
    pub strike: bool,
}

/// A block's text without its marks, and the runs of it that are not plain (a line break in it is a hard one).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Text {
    pub text: String,
    pub spans: Vec<(Range<usize>, Style)>,
    /// Where each link of it leads, as written (`https://…`, `src/app.ts#L12`, `mailto:…`).
    pub links: Vec<(Range<usize>, String)>,
    /// Its pictures (`![alt](src)`): where each one's words are in the text, and its address as
    /// written.
    pub pictures: Vec<(Range<usize>, String)>,
    /// Its references, as written: links once their labels are defined.
    pub cited: Vec<Cited>,
}

/// A reference in a text, its marks as written: `[words][label]`, `[words][]` and `[label]` (`open` is `[` or `![`,
/// `close` the rest after the words), or a note's `[^label]` (`open` is all of it, `close` empty after it).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Cited {
    pub open: Range<usize>,
    pub close: Range<usize>,
    /// Its label as matched ([`label`]); a note's begins with `^`.
    pub label: String,
    pub picture: bool,
}

/// A callout's kind (`> [!NOTE]` and GitHub's four others).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Callout {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl Callout {
    fn of(word: &str) -> Option<Callout> {
        Some(match word.to_ascii_lowercase().as_str() {
            "note" => Callout::Note,
            "tip" => Callout::Tip,
            "important" => Callout::Important,
            "warning" => Callout::Warning,
            "caution" => Callout::Caution,
            _ => return None,
        })
    }

    /// Its name, as its title says it when none is written.
    pub fn name(self) -> &'static str {
        match self {
            Callout::Note => "Note",
            Callout::Tip => "Tip",
            Callout::Important => "Important",
            Callout::Warning => "Warning",
            Callout::Caution => "Caution",
        }
    }
}

/// How a table's column is aligned, as its delimiter row says (`:--`, `:-:`, `--:`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Block {
    Paragraph(Text),
    /// Its level, from 1.
    Heading(u8, Text),
    /// A list's item: how deep it is nested (from 0), its bullet or number (none: a further paragraph of the item
    /// before it), its task box (`- [ ]`, `- [x]`: whether it is ticked), its text.
    Item {
        depth: u8,
        marker: String,
        task: Option<bool>,
        text: Text,
    },
    /// A block inside quotes (`quote` deep, 0: none) and under a list's item (`list`: the item's depth and one, 0:
    /// none), in a callout of this kind.
    Within {
        quote: u8,
        callout: Option<Callout>,
        list: u8,
        block: Box<Block>,
    },
    /// A callout's first line: its kind and its title (empty: its kind's name).
    Callout(Callout, Text),
    /// `[label]: address`: where references to the label lead; not drawn.
    Definition {
        label: String,
        to: String,
    },
    /// A note (`[^label]: text`), drawn where it is written, numbered as notes are written.
    Note {
        label: String,
        text: Text,
    },
    /// A fenced block: the language its fence names (lower case, may be none), the file it names after a colon
    /// (```` ```ts:src/app.ts ````, may be none), its lines, and whether its closing fence was written yet.
    Code {
        lang: String,
        name: String,
        text: String,
        closed: bool,
    },
    /// A table: its header's cells, its columns' alignments (as many), its rows (each as many cells).
    Table {
        head: Vec<Text>,
        align: Vec<Align>,
        rows: Vec<Vec<Text>>,
    },
    Rule,
}

/// What is being gathered from the lines read so far.
enum Open {
    Paragraph,
    Item {
        depth: u8,
        marker: String,
        task: Option<bool>,
    },
    /// A quote's lines, its marks taken off, read as blocks of their own when it ends.
    Quote,
    Note {
        label: String,
    },
}

/// How deep quotes are read into their blocks; deeper, a quote is its text.
const DEEPEST: u8 = 8;

fn close(open: &mut Option<(Open, String)>, out: &mut Vec<Block>, deep: u8) {
    if let Some((kind, raw)) = open.take() {
        let block = match kind {
            Open::Paragraph => Block::Paragraph(inline(raw.trim_end())),
            Open::Item { depth, marker, task } => Block::Item { depth, marker, task, text: inline(raw.trim_end()) },
            Open::Note { label } => Block::Note { label, text: inline(raw.trim_end()) },
            Open::Quote => return quoted(&raw, out, deep),
        };
        out.push(block);
    }
}

/// A quote's lines read into the blocks it holds, each [`Block::Within`] it: a callout's first line its title.
fn quoted(raw: &str, out: &mut Vec<Block>, deep: u8) {
    let first = raw.lines().next().unwrap_or("").trim();
    let kind = first
        .strip_prefix("[!")
        .and_then(|r| r.split_once(']'))
        .and_then(|(word, title)| Some((Callout::of(word)?, title.trim())));
    let (callout, body) = match kind {
        Some((k, title)) => {
            out.push(Block::Within {
                quote: 1,
                callout: Some(k),
                list: 0,
                block: Box::new(Block::Callout(k, inline(title))),
            });
            (Some(k), raw.split_once('\n').map(|(_, b)| b).unwrap_or(""))
        }
        None => (None, raw),
    };
    let inner = if deep >= DEEPEST {
        vec![Block::Paragraph(inline(body.trim()))]
    } else {
        read_in(body, Vec::new(), deep + 1).0
    };
    for b in inner {
        out.push(match b {
            Block::Within { quote, callout: c, list, block } => {
                Block::Within { quote: quote.saturating_add(1), callout: callout.or(c), list, block }
            }
            Block::Paragraph(t) if t.text.is_empty() => continue,
            b => Block::Within { quote: 1, callout, list: 0, block: Box::new(b) },
        });
    }
}

/// A block under a list's item `list - 1` deep (0: not under one).
fn under(block: Block, list: u8) -> Block {
    if list == 0 { block } else { Block::Within { quote: 0, callout: None, list, block: Box::new(block) } }
}

/// Which item a block indented so far is under, from the lists open: its depth and one (0: none).
fn nest(levels: &[usize], indent: usize) -> u8 {
    if indent < 2 { 0 } else { levels.iter().filter(|l| **l < indent).count().min(9) as u8 }
}

/// A label as references match it: in small letters, its spaces run together.
pub fn label(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A definition line (`[label]: address "title"`, `[^label]: text`): its label as written and what follows.
fn definition(rest: &str) -> Option<(&str, &str)> {
    let inner = rest.strip_prefix('[')?;
    let end = inner.find("]:")?;
    let label = &inner[..end];
    if label.trim().is_empty() || label.contains(['[', ']']) || label.len() > 200 {
        return None;
    }
    Some((label, inner[end + 2..].trim()))
}

/// A list item's text with its task box taken off: whether it is ticked, and the text after it.
fn task(text: &str) -> (Option<bool>, &str) {
    for (mark, ticked) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
        if let Some(rest) = text.strip_prefix(mark)
            && (rest.is_empty() || rest.starts_with([' ', '\t']))
        {
            return (Some(ticked), rest.trim_start());
        }
    }
    (None, text)
}

/// How many times `c` is repeated from `at`.
fn run(b: &[u8], at: usize, c: u8) -> usize {
    b[at.min(b.len())..].iter().take_while(|x| **x == c).count()
}

/// A fence's opening: its character, its length, the language it names, the file it names.
fn fence(rest: &str) -> Option<(u8, usize, String, String)> {
    let c = *rest.as_bytes().first()?;
    if c != b'`' && c != b'~' {
        return None;
    }
    let n = run(rest.as_bytes(), 0, c);
    let info = rest[n..].trim();
    if n < 3 || (c == b'`' && info.contains('`')) {
        return None;
    }
    let word = info.split(|x: char| x.is_whitespace() || x == ',' || x == '{').next().unwrap_or("");
    let (lang, name) = word.split_once(':').unwrap_or((word, ""));
    Some((c, n, lang.to_lowercase(), name.to_string()))
}

/// A table row's cells: the outer pipes taken off, split at each pipe not escaped (`\|` is a pipe in a cell).
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = if line.ends_with('|') && !line.ends_with("\\|") { &line[..line.len() - 1] } else { line };
    let mut out = vec![String::new()];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                out.last_mut().expect("one").push('|');
                chars.next();
            }
            '|' => out.push(String::new()),
            c => out.last_mut().expect("one").push(c),
        }
    }
    out.into_iter().map(|c| c.trim().to_string()).collect()
}

/// A table's delimiter row (`| --- | :-: |`): its columns' alignments.
fn delimiter(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') || !line.contains('|') {
        return None;
    }
    cells(line)
        .iter()
        .map(|c| {
            let (left, right) = (c.starts_with(':'), c.ends_with(':'));
            let dashes = c.trim_matches(':');
            if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                _ => Align::None,
            })
        })
        .collect()
}

/// A row read into as many cells as the table has columns (the missing ones empty, those over dropped).
fn row(line: &str, columns: usize) -> Vec<Text> {
    let mut cells: Vec<Text> = cells(line).iter().map(|c| inline(c)).collect();
    cells.resize(columns, Text::default());
    cells
}

fn heading(rest: &str) -> Option<(u8, &str)> {
    let n = run(rest.as_bytes(), 0, b'#');
    let after = &rest[n..];
    if !(1..=6).contains(&n) || !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    let text = after.trim();
    // Closing #s, when they stand apart.
    let cut = text.trim_end_matches('#');
    let text = if cut.is_empty() || cut.ends_with(' ') { cut.trim_end() } else { text };
    Some((n as u8, text))
}

/// A line of three or more of one of `-`, `*`, `_`, with nothing but spaces between.
fn rule(rest: &str) -> bool {
    let mut marks = rest.bytes().filter(|c| !c.is_ascii_whitespace());
    let Some(first) = marks.next() else { return false };
    matches!(first, b'-' | b'*' | b'_') && marks.clone().all(|c| c == first) && marks.count() >= 2
}

/// A list item's opening: its bullet or number as drawn, its number when it has one, and the text after.
fn item(rest: &str) -> Option<(String, Option<u64>, &str)> {
    let b = rest.as_bytes();
    let (marker, number, len) = match *b.first()? {
        b'-' | b'*' | b'+' => ("•".to_string(), None, 1),
        c if c.is_ascii_digit() => {
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if digits > 9 || !matches!(b.get(digits), Some(b'.' | b')')) {
                return None;
            }
            (format!("{}.", &rest[..digits]), rest[..digits].parse().ok(), digits + 1)
        }
        _ => return None,
    };
    match b.get(len) {
        None => Some((marker, number, "")),
        Some(b' ' | b'\t') => Some((marker, number, rest[len + 1..].trim_start())),
        _ => None,
    }
}

/// The text read into its blocks.
pub fn parse(src: &str) -> Vec<Block> {
    read(src, Vec::new()).0
}

/// A place in a text the reading can go on from with no word to come changing the blocks before it: where a line
/// begins (its offset in the text read), how many blocks are before it, and the indents of the lists open there.
#[derive(Clone, Debug, Default, PartialEq)]
struct Settled {
    at: usize,
    blocks: usize,
    levels: Vec<usize>,
}

#[cfg(test)]
thread_local! {
    /// How many bytes were read into blocks (for the tests).
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The text read into its blocks, from a place where the lists open had these indents (none: from a text's
/// beginning); and the last place in it the reading can go on from. A place is settled when nothing is being
/// gathered there (no paragraph, item or quote open) and the line before it was read without looking at its line,
/// or its line is whole (a line break after it): then the text after it cannot change the blocks before it.
fn read(src: &str, levels: Vec<usize>) -> (Vec<Block>, Option<Settled>) {
    read_in(src, levels, 0)
}

/// [`read`], `deep` quotes in.
fn read_in(src: &str, levels: Vec<usize>, deep: u8) -> (Vec<Block>, Option<Settled>) {
    #[cfg(test)]
    READ.with(|r| r.set(r.get() + src.len()));
    let mut out = Vec::new();
    let mut open: Option<(Open, String)> = None;
    // The indents of the lists open, the outermost first.
    let mut levels = levels;
    let mut settled = None;
    // The line read last looked at the one after it (a table's).
    let mut looked = false;
    let mut lines = src.lines();
    while let Some(line) = lines.next() {
        let at = line.as_ptr() as usize - src.as_ptr() as usize;
        let whole = src[at + line.len()..].starts_with(['\n', '\r']);
        if open.is_none() && (!looked || whole) {
            settled = Some(Settled { at, blocks: out.len(), levels: levels.clone() });
        }
        looked = false;
        let rest = line.trim_start();
        let indent = line[..line.len() - rest.len()].bytes().map(|c| if c == b'\t' { 4 } else { 1 }).sum::<usize>();
        if rest.is_empty() {
            close(&mut open, &mut out, deep);
            continue;
        }
        // A table: a row of cells and, under it, its delimiter row with as many. Under a list's item too, indented.
        let list = nest(&levels, indent);
        let maybe_table = rest.contains('|')
            && match open {
                Some((Open::Quote, _)) => false,
                Some((Open::Item { .. }, _)) => list > 0,
                _ => true,
            };
        looked |= maybe_table;
        if maybe_table
            && let Some(align) = lines.clone().next().and_then(delimiter)
            && cells(rest).len() == align.len()
        {
            close(&mut open, &mut out, deep);
            if list == 0 {
                levels.clear();
            }
            lines.next();
            let head = row(rest, align.len());
            let mut rows = Vec::new();
            while let Some(next) = lines.clone().next() {
                if next.trim().is_empty() || !next.contains('|') {
                    break;
                }
                rows.push(row(next, align.len()));
                lines.next();
            }
            out.push(under(Block::Table { head, align, rows }, list));
            continue;
        }
        if let Some((c, n, lang, name)) = fence(rest) {
            close(&mut open, &mut out, deep);
            if indent == 0 {
                levels.clear();
            }
            let (mut text, mut closed) = (String::new(), false);
            for l in lines.by_ref() {
                let t = l.trim_start();
                if run(t.as_bytes(), 0, c) >= n && t.trim_start_matches(c as char).trim().is_empty() {
                    closed = true;
                    break;
                }
                // The fence's own indent is not the code's.
                let own = l.len() - t.len();
                text.push_str(&l[own.min(indent)..]);
                text.push('\n');
            }
            text.pop();
            out.push(under(Block::Code { lang, name, text, closed }, list));
            continue;
        }
        if let Some((level, text)) = heading(rest) {
            close(&mut open, &mut out, deep);
            levels.clear();
            out.push(Block::Heading(level, inline(text)));
            continue;
        }
        // A paragraph underlined is a heading.
        if matches!(open, Some((Open::Paragraph, _))) && rest.trim_end().bytes().all(|c| c == b'=' || c == b'-') {
            let all = |c: u8| rest.trim_end().bytes().all(|x| x == c);
            if all(b'=') || (all(b'-') && rest.trim_end().len() >= 2) {
                let raw = open.take().map(|(_, raw)| raw).unwrap_or_default();
                out.push(Block::Heading(if all(b'=') { 1 } else { 2 }, inline(raw.trim_end())));
                continue;
            }
        }
        if rule(rest) {
            close(&mut open, &mut out, deep);
            levels.clear();
            out.push(Block::Rule);
            continue;
        }
        if let Some(quoted) = rest.strip_prefix('>') {
            let quoted = quoted.strip_prefix(' ').unwrap_or(quoted);
            match &mut open {
                Some((Open::Quote, raw)) => {
                    raw.push('\n');
                    raw.push_str(quoted);
                }
                _ => {
                    close(&mut open, &mut out, deep);
                    levels.clear();
                    open = Some((Open::Quote, quoted.to_string()));
                }
            }
            continue;
        }
        // A link's definition or a note, where no paragraph goes on.
        if matches!(open, None | Some((Open::Note { .. }, _)))
            && let Some((name, after)) = definition(rest)
        {
            if let Some(note) = name.strip_prefix('^') {
                close(&mut open, &mut out, deep);
                levels.clear();
                open = Some((Open::Note { label: format!("^{}", label(note)) }, after.to_string()));
                continue;
            }
            let to = target(after);
            if !to.is_empty() {
                close(&mut open, &mut out, deep);
                levels.clear();
                out.push(Block::Definition { label: label(name), to });
                continue;
            }
        }
        if let Some((marker, number, text)) = item(rest)
            // Only a list that begins at 1 breaks into a paragraph ("... in\n1984. Then").
            && !(matches!(open, Some((Open::Paragraph, _))) && number.is_some_and(|n| n != 1))
        {
            close(&mut open, &mut out, deep);
            while levels.last().is_some_and(|l| *l > indent) {
                levels.pop();
            }
            if levels.last() != Some(&indent) {
                levels.push(indent);
            }
            let depth = (levels.len() - 1).min(8) as u8;
            let (task, text) = task(text);
            open = Some((Open::Item { depth, marker, task }, text.to_string()));
            continue;
        }
        // A quote whose last line was marked empty ends at a line with no mark.
        if matches!(&open, Some((Open::Quote, raw)) if raw.ends_with('\n') || raw.lines().last().is_none_or(|l| l.trim().is_empty()))
        {
            close(&mut open, &mut out, deep);
        }
        match &mut open {
            Some((Open::Quote, raw)) => {
                // A line with no mark goes on the quote's paragraph.
                raw.push('\n');
                raw.push_str(rest);
            }
            Some((kind, raw)) => {
                // Two spaces or a backslash at a line's end break the line; a table's rows stay rows.
                let hard = raw.ends_with("  ") || raw.ends_with('\\');
                let row = matches!(kind, Open::Paragraph) && rest.starts_with('|');
                let kept = raw.trim_end_matches('\\').trim_end().len();
                raw.truncate(kept);
                raw.push(if hard || row { '\n' } else { ' ' });
                raw.push_str(rest);
            }
            None if !levels.is_empty() && indent >= 2 => {
                let depth = (levels.len() - 1).min(8) as u8;
                open = Some((Open::Item { depth, marker: String::new(), task: None }, rest.to_string()));
            }
            None => {
                levels.clear();
                open = Some((Open::Paragraph, rest.to_string()));
            }
        }
    }
    close(&mut open, &mut out, deep);
    (out, settled)
}

/// A text written a piece at a time (an answer as it streams) read into its blocks each time it grows: the blocks
/// no word to come can change are kept as they were read (the same blocks, so what compares them finds them the
/// same at once), and only the text after them is read again. A text that is not the one before grown is read
/// whole.
#[derive(Default)]
pub struct Stream {
    /// The text read last.
    text: String,
    /// The blocks before `from.at`, settled.
    kept: Vec<std::rc::Rc<Block>>,
    from: Settled,
}

impl Stream {
    pub fn read(&mut self, src: &str) -> Vec<std::rc::Rc<Block>> {
        if src.starts_with(self.text.as_str()) {
            self.text.push_str(&src[self.text.len()..]);
        } else {
            *self = Stream { text: src.to_string(), ..Stream::default() };
        }
        let (blocks, settled) = read(&src[self.from.at..], self.from.levels.clone());
        let blocks: Vec<std::rc::Rc<Block>> = blocks.into_iter().map(std::rc::Rc::new).collect();
        let mut all = self.kept.clone();
        all.extend(blocks.iter().cloned());
        if let Some(s) = settled {
            self.kept.extend(blocks[..s.blocks].iter().cloned());
            self.from = Settled { at: self.from.at + s.at, blocks: self.kept.len(), levels: s.levels };
        }
        all
    }
}

/// What a block's views weigh besides its words, in bytes of plain prose that weigh as much: a paragraph, a heading,
/// a quote, a rule (about 130 KB of views and layout each, its words some 0.8 KB a byte).
pub const BLOCK: usize = 160;
/// A list item's marker, besides its block.
pub const ITEM: usize = 32;
/// A fenced block's box (its bar, its buttons, its lines' list: some 600 KB), and each of its lines.
pub const CODE: usize = 800;
pub const LINE: usize = 8;
/// A table's cell (some 110 KB: its own text view and box).
pub const CELL: usize = 150;

/// What a block's views weigh, roughly, as the bytes of plain prose whose views weigh as much: its box, and its
/// words. By what the views are, not by the words' bytes alone: 1 KB of a table or of small code blocks weighs some
/// eight times what 1 KB of paragraphs does.
pub fn weight(b: &Block) -> usize {
    match b {
        Block::Paragraph(t) | Block::Heading(_, t) | Block::Callout(_, t) | Block::Note { text: t, .. } => {
            BLOCK + t.text.len()
        }
        Block::Item { text, .. } => BLOCK + ITEM + text.text.len(),
        Block::Within { block, .. } => weight(block),
        Block::Definition { to, .. } => ITEM + to.len(),
        Block::Code { text, .. } => CODE + text.len() + LINE * text.lines().count(),
        Block::Table { head, rows, .. } => {
            let cells = head.iter().chain(rows.iter().flatten());
            BLOCK + cells.map(|c| CELL + c.text.len()).sum::<usize>()
        }
        Block::Rule => BLOCK,
    }
}

/// What a text's blocks weigh ([`weight`]), told from its lines without reading it into blocks: a fence and its
/// lines, a table's rows by their cells, a heading, a list item, a paragraph's lines (a block for each run of them).
/// Near what the blocks read from it weigh, at a scan of its bytes.
pub fn weigh(src: &str) -> usize {
    let (mut sum, mut fence, mut open) = (0, None::<&str>, false);
    for line in src.lines() {
        // A quote's lines are weighed as what they hold.
        let mut t = line.trim_start();
        while let Some(inner) = t.strip_prefix('>') {
            t = inner.trim_start();
        }
        if let Some(f) = fence {
            if t.starts_with(f) && t.trim_start_matches(f.as_bytes()[0] as char).trim().is_empty() {
                fence = None;
            } else {
                sum += LINE + line.len();
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            sum += CODE;
            open = false;
        } else if t.trim_end().is_empty() {
            open = false;
        } else if t.starts_with('|') {
            sum += t.matches('|').count().saturating_sub(1) * CELL + t.len();
            if !open {
                sum += BLOCK;
            }
            open = true;
        } else if t.starts_with('#') {
            sum += BLOCK + t.len();
            open = false;
        } else if list_line(t) {
            sum += BLOCK + ITEM + t.len();
            open = true;
        } else {
            if !open {
                sum += BLOCK;
            }
            sum += t.len();
            open = true;
        }
    }
    sum
}

/// Whether a line begins a list's item: a bullet (`-`, `*`, `+`) or a number (`1.`, `1)`) and a space.
fn list_line(t: &str) -> bool {
    let b = t.as_bytes();
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    match (b.first(), digits) {
        (Some(b'-' | b'*' | b'+'), _) => b.get(1) == Some(&b' '),
        (_, 1..=9) => matches!(b.get(digits), Some(b'.' | b')')) && b.get(digits + 1) == Some(&b' '),
        _ => false,
    }
}

/// A block's text read: its marks taken out, the runs they made kept.
pub fn inline(src: &str) -> Text {
    let mut out = Text::default();
    walk(src, Style::default(), &mut out);
    out
}

fn push(out: &mut Text, s: &str, style: Style) {
    if s.is_empty() {
        return;
    }
    let start = out.text.len();
    out.text.push_str(s);
    if style != Style::default() {
        match out.spans.last_mut() {
            Some((r, st)) if *st == style && r.end == start => r.end = out.text.len(),
            _ => out.spans.push((start..out.text.len(), style)),
        }
    }
}

/// A letter or a digit (a letter beyond ASCII too): what `_` inside a word stands next to.
fn word(c: Option<&u8>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || *c >= 0x80)
}

/// Where the run of `n` backticks that closes a code span is, looked for from `from`.
fn closing_ticks(b: &[u8], from: usize, n: usize) -> Option<usize> {
    let mut j = from;
    while j < b.len() {
        if b[j] == b'`' {
            let m = run(b, j, b'`');
            if m == n {
                return Some(j);
            }
            j += m;
        } else {
            j += 1;
        }
    }
    None
}

/// Where the `n` of `c` that close an emphasis are, looked for from `from` (code spans and escapes passed over).
fn closer(b: &[u8], from: usize, c: u8, n: usize) -> Option<usize> {
    let mut j = from;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'`' => {
                let m = run(b, j, b'`');
                j = closing_ticks(b, j + m, m).map(|e| e + m).unwrap_or(j + m);
            }
            x if x == c => {
                let m = run(b, j, c);
                let closes =
                    j > from && !b[j - 1].is_ascii_whitespace() && m >= n && (c == b'*' || !word(b.get(j + m)));
                // `**` met while a single `*` is open is a bold inside it.
                if closes && !(n == 1 && m == 2) {
                    return Some(j + (m - n));
                }
                j += m;
            }
            _ => j += 1,
        }
    }
    None
}

/// Where the `]` that closes the `[` at `at` is (code spans and escapes passed over, brackets inside paired).
fn bracket_end(b: &[u8], at: usize) -> Option<usize> {
    let (mut j, mut depth) = (at + 1, 0usize);
    loop {
        match *b.get(j)? {
            b'\\' => j += 1,
            b'`' => {
                let m = run(b, j, b'`');
                j = closing_ticks(b, j + m, m).map(|e| e + m).unwrap_or(j + m) - 1;
            }
            b'[' => depth += 1,
            b']' if depth == 0 => return Some(j),
            b']' => depth -= 1,
            _ => {}
        }
        j += 1;
    }
}

/// A link's parts, `[` being at `at`: where its text ends, and where the whole of it ends.
fn link(b: &[u8], at: usize) -> Option<(usize, usize)> {
    let text_end = bracket_end(b, at)?;
    if b.get(text_end + 1) != Some(&b'(') {
        return None;
    }
    let (mut j, mut depth) = (text_end + 2, 0usize);
    loop {
        match *b.get(j)? {
            b'\n' => return None,
            b'(' => depth += 1,
            b')' if depth == 0 => return Some((text_end, j + 1)),
            b')' => depth -= 1,
            _ => {}
        }
        j += 1;
    }
}

/// Where a link leads, from what its parentheses hold: the address without its angle brackets or its title.
fn target(inner: &str) -> String {
    let inner = inner.trim();
    if let Some(rest) = inner.strip_prefix('<') {
        return rest.split('>').next().unwrap_or("").to_string();
    }
    inner.split_whitespace().next().unwrap_or("").to_string()
}

/// A reference's parts, `[` being at `at` (no link's parentheses after it): where its words end, where it ends, its
/// label, and whether it is a note's (`[^label]`).
fn reference(s: &str, at: usize) -> Option<(usize, usize, String, bool)> {
    let b = s.as_bytes();
    let text_end = bracket_end(b, at)?;
    let words = &s[at + 1..text_end];
    if words.trim().is_empty() || words.contains('\n') || words.len() > 400 {
        return None;
    }
    if let Some(note) = words.strip_prefix('^') {
        let plain = !note.is_empty() && !note.contains(|c: char| c.is_whitespace() || c == '[' || c == ']');
        return plain.then(|| (text_end, text_end + 1, format!("^{}", label(note)), true));
    }
    if b.get(text_end + 1) == Some(&b'[') {
        let close = s[text_end + 2..].find([']', '[', '\n']).map(|n| text_end + 2 + n)?;
        if b[close] != b']' {
            return None;
        }
        let named = &s[text_end + 2..close];
        let name = if named.trim().is_empty() { words } else { named };
        return Some((text_end, close + 1, label(name), false));
    }
    Some((text_end, text_end + 1, label(words), false))
}

/// Where the run of `n` tildes that closes a struck run is, looked for from `from` (code spans and escapes passed
/// over): one with a letter before it.
fn tildes_end(b: &[u8], from: usize, n: usize) -> Option<usize> {
    let mut j = from;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'`' => {
                let m = run(b, j, b'`');
                j = closing_ticks(b, j + m, m).map(|e| e + m).unwrap_or(j + m);
            }
            b'~' => {
                let m = run(b, j, b'~');
                if m == n && j > from && !b[j - 1].is_ascii_whitespace() {
                    return Some(j);
                }
                j += m;
            }
            _ => j += 1,
        }
    }
    None
}

/// Where an address written bare ends: at a space, less the punctuation that closes the sentence around it.
fn address_end(s: &str, at: usize) -> usize {
    let end = s[at..].find(|c: char| c.is_whitespace() || c == '<' || c == '`').map(|n| at + n).unwrap_or(s.len());
    at + s[at..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"', '*', '_']).len()
}

fn walk(s: &str, style: Style, out: &mut Text) {
    let b = s.as_bytes();
    // Every place the text is cut at is an ASCII mark's, so no letter is cut in two.
    let (mut i, mut plain) = (0, 0);
    while i < b.len() {
        // The marked run taken: what it ends at, once what it holds has been pushed.
        let mut taken = None;
        match b[i] {
            b'\\' if b.get(i + 1).is_some_and(u8::is_ascii_punctuation) => {
                push(out, &s[plain..i], style);
                push(out, &s[i + 1..i + 2], style);
                taken = Some(i + 2);
            }
            b'`' => {
                let n = run(b, i, b'`');
                match closing_ticks(b, i + n, n) {
                    Some(end) => {
                        push(out, &s[plain..i], style);
                        let mut code = &s[i + n..end];
                        if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                            code = &code[1..code.len() - 1];
                        }
                        push(out, code, Style { code: true, ..style });
                        taken = Some(end + n);
                    }
                    None => i += n,
                }
            }
            c @ (b'*' | b'_') => {
                let all = run(b, i, c);
                let n = all.min(3);
                let opens = all <= 3
                    && b.get(i + n).is_some_and(|x| !x.is_ascii_whitespace())
                    && (c == b'*' || !word(i.checked_sub(1).and_then(|p| b.get(p))));
                match closer(b, i + n, c, n).filter(|_| opens) {
                    Some(end) => {
                        push(out, &s[plain..i], style);
                        let inner = Style { bold: style.bold || n >= 2, italic: style.italic || n != 2, ..style };
                        walk(&s[i + n..end], inner, out);
                        taken = Some(end + n);
                    }
                    None => i += all,
                }
            }
            b'~' => {
                let n = run(b, i, b'~');
                let opens = n <= 2 && b.get(i + n).is_some_and(|x| !x.is_ascii_whitespace());
                match tildes_end(b, i + n, n).filter(|_| opens) {
                    Some(end) => {
                        push(out, &s[plain..i], style);
                        walk(&s[i + n..end], Style { strike: true, ..style }, out);
                        taken = Some(end + n);
                    }
                    None => i += n,
                }
            }
            b'[' | b'!' => {
                let at = if b[i] == b'!' { i + 1 } else { i };
                match if b.get(at) == Some(&b'[') { link(b, at) } else { None } {
                    Some((text_end, end)) => {
                        push(out, &s[plain..i], style);
                        let linked = Style { link: true, ..style };
                        let target = target(&s[text_end + 2..end - 1]);
                        let from = out.text.len();
                        if text_end == at + 1 {
                            push(out, &s[text_end + 2..end - 1], linked);
                        } else {
                            walk(&s[at + 1..text_end], linked, out);
                        }
                        if b[i] == b'!' && !target.is_empty() {
                            out.pictures.push((from..out.text.len(), target.clone()));
                        }
                        if out.text.len() > from && !target.is_empty() {
                            out.links.push((from..out.text.len(), target));
                        }
                        taken = Some(end);
                    }
                    // A reference: kept as written, with where its marks are.
                    None => match if b.get(at) == Some(&b'[') { reference(s, at) } else { None } {
                        Some((text_end, end, label, note)) => {
                            push(out, &s[plain..i], style);
                            let from = out.text.len();
                            if note {
                                push(out, &s[i..end], style);
                                let all = from..out.text.len();
                                out.cited.push(Cited {
                                    open: all,
                                    close: out.text.len()..out.text.len(),
                                    label,
                                    picture: false,
                                });
                            } else {
                                push(out, &s[i..at + 1], style);
                                let open = from..out.text.len();
                                walk(&s[at + 1..text_end], style, out);
                                let after = out.text.len();
                                push(out, &s[text_end..end], style);
                                let close = after..out.text.len();
                                out.cited.push(Cited { open, close, label, picture: b[i] == b'!' });
                            }
                            taken = Some(end);
                        }
                        None => i += 1,
                    },
                }
            }
            b'<' => {
                let end = s[i..].find('>').map(|n| i + n);
                let address = end.map(|e| &s[i + 1..e]).filter(|a| {
                    (a.starts_with("http://") || a.starts_with("https://") || a.starts_with("mailto:"))
                        && !a.contains(char::is_whitespace)
                });
                match (address, end) {
                    (Some(a), Some(end)) => {
                        push(out, &s[plain..i], style);
                        let from = out.text.len();
                        push(out, a, Style { link: true, ..style });
                        out.links.push((from..out.text.len(), a.to_string()));
                        taken = Some(end + 1);
                    }
                    _ => i += 1,
                }
            }
            b'h' if !style.link
                && (s[i..].starts_with("http://") || s[i..].starts_with("https://"))
                && !word(i.checked_sub(1).and_then(|p| b.get(p))) =>
            {
                let end = address_end(s, i);
                push(out, &s[plain..i], style);
                let from = out.text.len();
                push(out, &s[i..end], Style { link: true, ..style });
                out.links.push((from..out.text.len(), s[i..end].to_string()));
                taken = Some(end);
            }
            _ => i += 1,
        }
        if let Some(end) = taken {
            i = end;
            plain = end;
        }
    }
    push(out, &s[plain.min(s.len())..], style);
}

/// What a text's references can lead to: its links' definitions by label, and its notes' numbers (in the order they
/// are written) by label (`^…`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definitions {
    pub links: std::collections::HashMap<String, String>,
    pub notes: std::collections::HashMap<String, usize>,
}

/// The definitions among a text's blocks (in quotes too). The first of a label is its own.
pub fn definitions(blocks: &[std::rc::Rc<Block>]) -> Definitions {
    fn add(b: &Block, d: &mut Definitions) {
        match b {
            Block::Definition { label, to } => {
                d.links.entry(label.clone()).or_insert_with(|| to.clone());
            }
            Block::Note { label, .. } => {
                let n = d.notes.len() + 1;
                d.notes.entry(label.clone()).or_insert(n);
            }
            Block::Within { block, .. } => add(block, d),
            _ => {}
        }
    }
    let mut d = Definitions::default();
    for b in blocks {
        add(b, &mut d);
    }
    d
}

/// Every place in `t` after `at` moved as `cut` bytes there become `put` (a place in what is cut goes to `at`).
fn shift(t: &mut Text, at: usize, cut: usize, put: usize) {
    let moved = |p: usize| {
        if p <= at {
            p
        } else if p >= at + cut {
            p - cut + put
        } else {
            at
        }
    };
    let r = |x: &mut Range<usize>| *x = moved(x.start)..moved(x.end);
    t.spans.iter_mut().for_each(|(x, _)| r(x));
    t.links.iter_mut().for_each(|(x, _)| r(x));
    t.pictures.iter_mut().for_each(|(x, _)| r(x));
    t.cited.iter_mut().for_each(|c| {
        r(&mut c.open);
        r(&mut c.close);
    });
}

/// `range` of the text replaced by `with`, in style `style` (none: as its neighbours), every run after it moved.
fn replace(t: &mut Text, range: Range<usize>, with: &str, style: Option<Style>) {
    shift(t, range.start, range.len(), with.len());
    t.text.replace_range(range.clone(), with);
    t.spans.retain(|(x, _)| !x.is_empty());
    if let Some(style) = style {
        let put = range.start..range.start + with.len();
        t.spans.retain(|(x, _)| x.end <= put.start || x.start >= put.end);
        t.spans.push((put, style));
        t.spans.sort_by_key(|(x, _)| x.start);
    }
}

/// A text with its references to what is defined drawn as links (their marks taken out, a note's as its number),
/// the others as written.
pub fn resolve(t: &Text, defs: &Definitions) -> Text {
    let mut out = t.clone();
    out.cited.clear();
    // The last first: what comes before it keeps its place.
    for c in t.cited.iter().rev() {
        if let Some(n) = defs.notes.get(&c.label) {
            let note = format!("[{n}]");
            let at = c.open.start;
            replace(&mut out, c.open.clone(), &note, Some(Style { link: true, ..Style::default() }));
            out.links.push((at..at + note.len(), format!("#fn-{}", &c.label[1..])));
        } else if let Some(to) = defs.links.get(&c.label) {
            replace(&mut out, c.close.clone(), "", None);
            replace(&mut out, c.open.clone(), "", None);
            let words = c.open.start..c.close.start - c.open.len();
            if words.is_empty() {
                continue;
            }
            if c.picture {
                out.pictures.push((words.clone(), to.clone()));
            }
            out.links.push((words, to.clone()));
        }
    }
    out.links.sort_by_key(|(r, _)| r.start);
    out.pictures.sort_by_key(|(r, _)| r.start);
    out
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: crate::state::Ui, _send: &crate::state::Send) {}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: crate::state::Ui, _m: &serde_json::Value, _send: &crate::state::Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(t: &Text) -> Vec<(&str, Style)> {
        t.spans.iter().map(|(r, s)| (&t.text[r.clone()], *s)).collect()
    }

    const BOLD: Style = Style { bold: true, italic: false, code: false, link: false, strike: false };
    const ITALIC: Style = Style { bold: false, italic: true, code: false, link: false, strike: false };
    const CODE: Style = Style { bold: false, italic: false, code: true, link: false, strike: false };
    const LINK: Style = Style { bold: false, italic: false, code: false, link: true, strike: false };
    const STRUCK: Style = Style { bold: false, italic: false, code: false, link: false, strike: true };

    /// A block in a quote.
    fn quoted(b: Block) -> Block {
        Block::Within { quote: 1, callout: None, list: 0, block: Box::new(b) }
    }

    #[test]
    fn a_table_is_read_with_its_alignments_and_rows_of_as_many_cells() {
        let src = "Before\n\n| Name | `Size` | Kind |\n|:--|--:|:-:|\n| a.rs | 12 | file \\| link |\n| b | 3\nafter |\n\nlast";
        let blocks = parse(src);
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        let Block::Table { head, align, rows } = &blocks[1] else { panic!("{blocks:?}") };
        assert_eq!(head.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Name", "Size", "Kind"]);
        assert_eq!(runs(&head[1]), [("Size", CODE)]);
        assert_eq!(align, &[Align::Left, Align::Right, Align::Center]);
        let texts: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(|c| c.text.as_str()).collect()).collect();
        assert_eq!(texts, [vec!["a.rs", "12", "file | link"], vec!["b", "3", ""], vec!["after", "", ""]]);
        // A header with no delimiter row under it yet (an answer being written) is a paragraph.
        assert!(matches!(parse("| a | b |")[..], [Block::Paragraph(_)]));
        // Nor is a row whose cells are not as many as the delimiter's a table.
        assert!(matches!(parse("| a | b |\n| --- |")[..], [Block::Paragraph(_)]));
        assert!(matches!(parse("a | b\n--|--\n1 | 2")[..], [Block::Table { .. }]));
    }

    #[test]
    fn a_fence_names_its_language_and_its_file() {
        let blocks = parse("```TS:src/App.ts\nlet a = 1\n```");
        assert_eq!(
            blocks,
            [Block::Code { lang: "ts".into(), name: "src/App.ts".into(), text: "let a = 1".into(), closed: true }]
        );
    }

    #[test]
    fn a_links_target_is_kept_with_its_text() {
        let t = inline(
            "See [the docs](https://x.dev/a \"Docs\"), [app](<src/app.ts#L3>), <https://y.io> and https://z.org/b.",
        );
        let links: Vec<(&str, &str)> = t.links.iter().map(|(r, to)| (&t.text[r.clone()], to.as_str())).collect();
        assert_eq!(
            links,
            [
                ("the docs", "https://x.dev/a"),
                ("app", "src/app.ts#L3"),
                ("https://y.io", "https://y.io"),
                ("https://z.org/b", "https://z.org/b")
            ]
        );
    }

    #[test]
    fn a_texts_marks_become_its_runs() {
        let t = inline("A **bold** and *slanted* and `let x = 1;` word, and [the docs](https://x.dev/a).");
        assert_eq!(t.text, "A bold and slanted and let x = 1; word, and the docs.");
        assert_eq!(runs(&t), [("bold", BOLD), ("slanted", ITALIC), ("let x = 1;", CODE), ("the docs", LINK)]);
        let t = inline("***both*** and __bold__ and _slanted_, **with `code` in it**");
        assert_eq!(t.text, "both and bold and slanted, with code in it");
        let both = Style { bold: true, italic: true, ..Style::default() };
        let bold_code = Style { bold: true, code: true, ..Style::default() };
        assert_eq!(
            runs(&t),
            [
                ("both", both),
                ("bold", BOLD),
                ("slanted", ITALIC),
                ("with ", BOLD),
                ("code", bold_code),
                (" in it", BOLD)
            ]
        );
        let t = inline("*a **b** c*");
        assert_eq!(t.text, "a b c");
        assert_eq!(runs(&t)[1], ("b", both));
    }

    #[test]
    fn what_is_not_a_mark_stays_as_written() {
        assert_eq!(inline("snake_case_name and 2 * 3 * 4").spans, []);
        assert_eq!(inline("snake_case_name and 2 * 3 * 4").text, "snake_case_name and 2 * 3 * 4");
        // Not closed yet (the answer is still being written): the mark itself.
        assert_eq!(inline("a **bold beginning").text, "a **bold beginning");
        assert_eq!(inline("a `code beginning").text, "a `code beginning");
        assert_eq!(inline("a [link](https://x").text, "a [link](https://x");
        assert_eq!(inline(r"\*not slanted\*").text, "*not slanted*");
        // Marks inside code are code.
        let t = inline("`**a**` and ``a ` b``");
        assert_eq!(runs(&t), [("**a**", CODE), ("a ` b", CODE)]);
    }

    #[test]
    fn addresses_are_links() {
        let t = inline("See https://example.com/a_b?c=1. Or <https://x.dev>, or ![a picture](p.png)");
        assert_eq!(t.text, "See https://example.com/a_b?c=1. Or https://x.dev, or a picture");
        assert_eq!(runs(&t), [("https://example.com/a_b?c=1", LINK), ("https://x.dev", LINK), ("a picture", LINK)]);
        assert_eq!(t.pictures, [(54..63, "p.png".to_string())], "a picture is known as one, with its address");
        assert_eq!(
            inline("![](a.svg) [x](b.png)").pictures,
            [(0..5, "a.svg".to_string())],
            "one without words, its address as its words"
        );
    }

    #[test]
    fn lines_become_blocks() {
        let blocks = parse("# Title\n\nOne line\nand its next.\n\n## Second ##\nText\n===\n---\n> quoted\n> more\n");
        assert_eq!(
            blocks,
            [
                Block::Heading(1, inline("Title")),
                Block::Paragraph(inline("One line and its next.")),
                Block::Heading(2, inline("Second")),
                Block::Heading(1, inline("Text")),
                Block::Rule,
                quoted(Block::Paragraph(inline("quoted more"))),
            ]
        );
        assert_eq!(parse("a  \nb\n| x |\n| y |")[0], Block::Paragraph(inline("a\nb\n| x |\n| y |")));
        assert_eq!(parse("#not a heading"), [Block::Paragraph(inline("#not a heading"))]);
    }

    #[test]
    fn lists_keep_their_depth_and_their_numbers() {
        let it =
            |depth, marker: &str, text| Block::Item { depth, marker: marker.into(), task: None, text: inline(text) };
        let blocks = parse(
            "- one\n  continued\n- two\n  - inner\n    1. first\n    2. second\n- three\n\n  More of three.\n\nAfter.",
        );
        assert_eq!(
            blocks,
            [
                it(0, "•", "one continued"),
                it(0, "•", "two"),
                it(1, "•", "inner"),
                it(2, "1.", "first"),
                it(2, "2.", "second"),
                it(0, "•", "three"),
                it(0, "", "More of three."),
                Block::Paragraph(inline("After.")),
            ]
        );
        assert_eq!(parse("It was\n1984. Then")[0], Block::Paragraph(inline("It was 1984. Then")));
        assert_eq!(parse("* * *"), [Block::Rule]);
        assert_eq!(parse("3) third")[0], it(0, "3.", "third"));
    }

    #[test]
    fn a_fence_is_code_closed_or_not() {
        let blocks = parse("Run:\n```Rust title\nfn main() {\n    let a = \"**x**\";\n}\n```\nDone.");
        assert_eq!(
            blocks,
            [
                Block::Paragraph(inline("Run:")),
                Block::Code {
                    lang: "rust".into(),
                    name: String::new(),
                    text: "fn main() {\n    let a = \"**x**\";\n}".into(),
                    closed: true,
                },
                Block::Paragraph(inline("Done.")),
            ]
        );
        // Still being written.
        assert_eq!(
            parse("```sh\nls -la\n# not a heading"),
            [Block::Code {
                lang: "sh".into(),
                name: String::new(),
                text: "ls -la\n# not a heading".into(),
                closed: false
            }]
        );
        assert_eq!(
            parse("~~~\n```\n~~~"),
            [Block::Code { lang: String::new(), name: String::new(), text: "```".into(), closed: true }]
        );
        // Under a list's item, its indent is the fence's, not the code's.
        assert_eq!(
            parse("- so:\n  ```py\n  if x:\n      y()\n  ```")[1],
            under(
                Block::Code { lang: "py".into(), name: String::new(), text: "if x:\n    y()".into(), closed: true },
                1
            )
        );
    }

    #[test]
    fn every_beginning_of_an_answer_reads() {
        let all = "# Zusammenfassung — “naïve” ✓\n\nDas **Ergebnis** ist `größer` als *erwartet* (siehe [Doku](https://x.dev/ä)).\n\n1. Erstens: `café`\n   - 日本語 **太字** _斜体_\n2. Zweitens \\* kein Stern\n\n```rust\nlet s = \"héllo\"; // ✓\n```\n\n> Zitat mit <https://x.dev> und https://y.dev/ü.\n\n| a | b |\n|---|---|\n| ä | ö |\n";
        let whole: String = parse(all)
            .iter()
            .map(|b| match b {
                Block::Paragraph(t) | Block::Heading(_, t) | Block::Item { text: t, .. } => t.text.clone(),
                Block::Within { block, .. } => match &**block {
                    Block::Paragraph(t) => t.text.clone(),
                    _ => String::new(),
                },
                Block::Code { text, .. } => text.clone(),
                Block::Table { head, rows, .. } => {
                    head.iter().chain(rows.iter().flatten()).map(|c| c.text.as_str()).collect::<String>()
                }
                _ => String::new(),
            })
            .collect();
        assert!(whole.contains("größer") && whole.contains("太字") && whole.contains("héllo"));
        for end in (0..=all.len()).filter(|n| all.is_char_boundary(*n)) {
            for block in parse(&all[..end]) {
                if let Block::Paragraph(t) | Block::Heading(_, t) | Block::Item { text: t, .. } = block {
                    for (r, _) in &t.spans {
                        assert!(t.text.get(r.clone()).is_some(), "a run within its text, at letters' bounds");
                    }
                }
            }
        }
    }

    /// Texts that make every kind of block, and the turns a later line takes with an earlier one: an underline
    /// making a paragraph a heading, a delimiter row making a row a table, nested lists going on after a blank line,
    /// a fence swallowing what follows until it is closed, a quote and a paragraph going on over lines.
    const STREAMED: &[&str] = &[
        "# Plan\n\nFirst we **read** the `tokens`.\nThen we parse\nthem.\n\nTitle\n=====\n\nSub\n--\n\n---\n\nend",
        "- one\n- two\n  - deep\n    more of it\n\n  still two\n- three\n\n1. a\n2. b\n\n10. c\nafter",
        "a | b\n|---|:-:|\n| 1 | 2 |\n| 3 | 4 |\n\nnot | a table\nreally\n\n| x |\n| - |\nrow | here\n",
        "```rust\nfn main() {}\n\n# not a heading\n```\n\n~~~\nopen fence to the end\n\n- not a list",
        "> quoted\n> more\n>\n> after a break\n\nplain\r\nwith CRLF\r\n\r\n* star\r\n\r\n  ```\r\n  code\r\n  ```\r\n",
        "Ünïcødé **größer** 太字 `héllo`\n\n\t- tabbed item\n\n  - in\n\n|a|b|\n|-|-|",
        "> [!WARNING] Mind\n> it **now**\n>\n> | a | b |\n> |---|---|\n> | 1 | 2 |\n>\n> ```sh\n> rm x\n> ```\n> > deeper\nlazy\n\nout",
        "- [ ] todo ~~old~~ ~new~\n- [x] done\n  | k | v |\n  |---|---|\n  | a | b |\n\n  ```\n  in item\n  ```\n- after",
        "See [the docs][d] and [Docs] and [^1], a[i][j].\n\n[d]: https://x.dev/a \"T\"\n[docs]: <b.md>\n[^1]: A note\ngoing on.\n[^2]: Two\n\nend",
    ];

    #[test]
    fn task_boxes_and_struck_words_are_read() {
        let blocks = parse("- [ ] todo\n- [x] done\n- [X]\n- [ ]not a box\n1. [x] numbered");
        let tasks: Vec<(Option<bool>, &str)> = blocks
            .iter()
            .map(|b| match b {
                Block::Item { task, text, .. } => (*task, text.text.as_str()),
                _ => panic!("{b:?}"),
            })
            .collect();
        assert_eq!(
            tasks,
            [
                (Some(false), "todo"),
                (Some(true), "done"),
                (Some(true), ""),
                (None, "[ ]not a box"),
                (Some(true), "numbered")
            ]
        );
        let t = inline("~~gone~~ and ~one~ but ~ not ~ and ~~~three~~~ and `~~code~~` and ~~open");
        assert_eq!(t.text, "gone and one but ~ not ~ and ~~~three~~~ and ~~code~~ and ~~open");
        assert_eq!(runs(&t)[..2], [("gone", STRUCK), ("one", STRUCK)]);
        let t = inline("~~**bold** gone~~");
        assert_eq!(runs(&t)[0], ("bold", Style { bold: true, strike: true, ..Style::default() }));
    }

    #[test]
    fn a_quote_holds_blocks_and_a_callout_its_title() {
        let blocks = parse(
            "> [!NOTE]\n> Read **this**.\n>\n> - one\n> - two\n>\n> | a | b |\n> |---|---|\n> | 1 | 2 |\n>\n> ```rs\n> fn a() {}\n> ```\n\nAfter.",
        );
        let within = |b: &Block| match b {
            Block::Within { quote, callout, list, block } => (*quote, *callout, *list, (**block).clone()),
            b => panic!("{b:?}"),
        };
        let note = Some(Callout::Note);
        assert_eq!(within(&blocks[0]), (1, note, 0, Block::Callout(Callout::Note, inline(""))));
        assert_eq!(within(&blocks[1]), (1, note, 0, Block::Paragraph(inline("Read **this**."))));
        assert!(matches!(within(&blocks[2]).3, Block::Item { depth: 0, .. }));
        assert!(matches!(within(&blocks[4]).3, Block::Table { ref rows, .. } if rows.len() == 1));
        assert!(matches!(within(&blocks[5]).3, Block::Code { ref lang, closed: true, .. } if lang == "rs"));
        assert_eq!(blocks[6], Block::Paragraph(inline("After.")));
        // A title of its own, a kind in any case; a kind not GitHub's is a quote's words.
        assert_eq!(within(&parse("> [!tip] Faster\n> go")[0]).3, Block::Callout(Callout::Tip, inline("Faster")));
        assert_eq!(within(&parse("> [!NOPE]\n> go")[0]).3, Block::Paragraph(inline("[!NOPE] go")));
        // Quotes in quotes, as deep as they go; a line with no mark goes on its paragraph, not after a marked empty one.
        let deep = parse("> a\n> > b\n> > > c\nlazy");
        assert_eq!(within(&deep[1]).0, 2);
        assert_eq!(within(&deep[2]), (3, None, 0, Block::Paragraph(inline("c lazy"))));
        assert_eq!(parse("> a\n>\nnot quoted")[1], Block::Paragraph(inline("not quoted")));
        let hundred = format!("{} end", ">".repeat(100));
        assert!(matches!(parse(&hundred)[..], [Block::Within { quote: 9, .. }]), "{:?}", parse(&hundred));
    }

    #[test]
    fn code_and_tables_under_a_lists_item_are_its() {
        let blocks = parse(
            "- a\n  | k | v |\n  |---|---|\n  | 1 | 2 |\n- b\n  - c\n\n    ```\n    x\n    ```\n\n| top | t |\n|---|---|",
        );
        assert!(
            matches!(&blocks[1], Block::Within { quote: 0, list: 1, block, .. } if matches!(**block, Block::Table { .. }))
        );
        assert!(matches!(&blocks[4], Block::Within { list: 2, block, .. } if matches!(**block, Block::Code { .. })));
        assert!(matches!(&blocks[5], Block::Table { .. }), "{:?}", blocks[5]);
    }

    fn defs_of(src: &str) -> Definitions {
        definitions(&parse(src).into_iter().map(std::rc::Rc::new).collect::<Vec<_>>())
    }

    #[test]
    fn references_lead_where_their_labels_are_defined_and_are_words_as_written_until_then() {
        let src = "See [the *docs*][D] and [Docs][], [docs], ![logo][pic] and a[i][j].\n\n[d]: https://x.dev/a \"T\"\n[DOCS]:  <b c.md>\n[pic]: logo.png";
        let blocks = parse(src);
        assert_eq!(blocks.len(), 4, "{blocks:?}");
        assert_eq!(blocks[1], Block::Definition { label: "d".into(), to: "https://x.dev/a".into() });
        assert_eq!(blocks[2], Block::Definition { label: "docs".into(), to: "b c.md".into() });
        let Block::Paragraph(t) = &blocks[0] else { panic!() };
        assert_eq!(t.text, "See [the docs][D] and [Docs][], [docs], ![logo][pic] and a[i][j].");
        let shown = resolve(t, &defs_of(src));
        assert_eq!(shown.text, "See the docs and Docs, docs, logo and a[i][j].");
        let links: Vec<(&str, &str)> =
            shown.links.iter().map(|(r, to)| (&shown.text[r.clone()], to.as_str())).collect();
        assert_eq!(
            links,
            [("the docs", "https://x.dev/a"), ("Docs", "b c.md"), ("docs", "b c.md"), ("logo", "logo.png")]
        );
        assert_eq!(shown.pictures, [(29..33, "logo.png".to_string())]);
        assert!(runs(&shown).contains(&("docs", ITALIC)), "{:?}", runs(&shown));
        // Nothing defined: as written.
        assert_eq!(resolve(t, &Definitions::default()).text, t.text);
        // A definition does not break into a paragraph.
        assert!(matches!(parse("words\n[a]: b")[..], [Block::Paragraph(_)]));
    }

    #[test]
    fn notes_are_numbered_as_written_and_their_references_show_the_number() {
        let src = "Said[^b] and[^a], not[^c].\n\n[^a]: First\ngoing on.\n[^b]: Second";
        let blocks = parse(src);
        assert_eq!(blocks[1], Block::Note { label: "^a".into(), text: inline("First going on.") });
        assert_eq!(blocks[2], Block::Note { label: "^b".into(), text: inline("Second") });
        let defs = defs_of(src);
        assert_eq!((defs.notes["^a"], defs.notes["^b"]), (1, 2));
        let Block::Paragraph(t) = &blocks[0] else { panic!() };
        let shown = resolve(t, &defs);
        assert_eq!(shown.text, "Said[2] and[1], not[^c].");
        assert_eq!(shown.links, [(4..7, "#fn-b".to_string()), (11..14, "#fn-a".to_string())]);
        assert_eq!(runs(&shown), [("[2]", LINK), ("[1]", LINK)]);
    }

    #[test]
    fn a_text_read_as_it_streams_reads_as_the_whole_text_does_at_every_point() {
        for &all in STREAMED {
            let mut stream = Stream::default();
            for end in (0..=all.len()).filter(|n| all.is_char_boundary(*n)) {
                let now: Vec<Block> = stream.read(&all[..end]).into_iter().map(|b| (*b).clone()).collect();
                assert_eq!(now, parse(&all[..end]), "at {end} of {all:?}");
            }
            // Pieces of other sizes, as a model streams them.
            for step in [3, 7, 16] {
                let mut stream = Stream::default();
                let mut end = 0;
                while end < all.len() {
                    end = (end + step).min(all.len());
                    while !all.is_char_boundary(end) {
                        end += 1;
                    }
                    let now: Vec<Block> = stream.read(&all[..end]).into_iter().map(|b| (*b).clone()).collect();
                    assert_eq!(now, parse(&all[..end]), "at {end} of {all:?}");
                }
            }
        }
        // Another text than the one before grown is read whole.
        let mut stream = Stream::default();
        stream.read("# one\n\npara");
        assert_eq!(
            stream.read("other\n\nwords").into_iter().map(|b| (*b).clone()).collect::<Vec<_>>(),
            parse("other\n\nwords")
        );
    }

    #[test]
    fn a_streamed_answer_reads_only_what_is_after_its_settled_blocks_and_keeps_them_the_same() {
        // An answer of 200 paragraphs, a list and code among them, streamed 20 bytes at a time.
        let all: String = (0..200)
            .map(|n| match n % 10 {
                3 => format!("- item {n} of the list\n- and its next\n\n"),
                7 => format!("```rust\nlet n = {n};\n```\n\n"),
                _ => format!("Paragraph {n} says **something** about `code` and goes on a while.\n\n"),
            })
            .collect();
        let mut stream = Stream::default();
        let before = READ.with(std::cell::Cell::get);
        let mut deltas = 0;
        let mut end = 0;
        let mut last: Vec<std::rc::Rc<Block>> = Vec::new();
        let mut spent = std::time::Duration::ZERO;
        let mut most_new = 0;
        while end < all.len() {
            end = (end + 20).min(all.len());
            let clock = std::time::Instant::now();
            let now = stream.read(&all[..end]);
            spent += clock.elapsed();
            // The blocks read before and settled are the very same blocks.
            let same = last.iter().zip(&now).take_while(|(a, b)| std::rc::Rc::ptr_eq(a, b)).count();
            most_new = most_new.max(last.len().saturating_sub(same));
            last = now;
            deltas += 1;
        }
        let read = READ.with(std::cell::Cell::get) - before;
        println!(
            "streamed {} bytes in {deltas} pieces: {read} bytes read into blocks, in {spent:?} ({:?} a piece), at \
             most {most_new} blocks made anew",
            all.len(),
            spent / deltas
        );
        assert!(most_new <= 2, "at most the last two blocks read again");
        assert_eq!(last.into_iter().map(|b| (*b).clone()).collect::<Vec<_>>(), parse(&all));
        // Each piece reads the block being written, not the whole answer again: some 2 to 3 times the text, where
        // reading it whole each time is some {deltas}/2 times.
        assert!(read < all.len() * 4, "{read} bytes read for a text of {}", all.len());
    }

    #[test]
    fn a_texts_weight_is_by_its_blocks_views_and_its_lines_tell_it_near_what_its_blocks_weigh() {
        let answer = "## What I found\n\nThe folder holds **two files** and a `src/` folder.\n\n```rust\nfn main() {\n    \
                      println!(\"hello\");\n}\n```\n\n- `notes.txt` says 42\n- `src/main.rs` prints\n\nTell me.";
        let codes: String = (0..40).map(|k| format!("```rust\nfn f{k}() {{\n    g({k});\n}}\n```\n\n")).collect();
        let table: String = std::iter::once("| a | b | c | d |\n|---|---|---|---|\n".to_string())
            .chain((0..60).map(|k| format!("| item_{k} | file | {k} | some words of a note |\n")))
            .collect();
        let prose: String = (0..20).map(|k| format!("{}.\n\n", "word ".repeat(100 + k))).collect();
        let bullets: String = (0..50).map(|k| format!("- Item {k}: {}\n", "w ".repeat(40))).collect();
        for (name, text) in [
            ("mix", answer.repeat(8)),
            ("codes", codes.clone()),
            ("table", table.clone()),
            ("prose", prose.clone()),
            ("bullets", bullets),
        ] {
            let read: usize = parse(&text).iter().map(weight).sum();
            let told = weigh(&text);
            assert!(told * 4 >= read * 3 && told * 3 <= read * 4, "{name}: {told} told, {read} read");
        }
        // By the views, not the bytes: small code blocks and tables weigh many times their bytes, prose about them.
        assert!(weigh(&codes) > 8 * codes.len(), "{} for {} bytes", weigh(&codes), codes.len());
        assert!(weigh(&table) > 4 * table.len(), "{} for {} bytes", weigh(&table), table.len());
        assert!(weigh(&prose) < prose.len() * 3 / 2, "{} for {} bytes", weigh(&prose), prose.len());
        assert_eq!(weigh(""), 0);
        // A fence not closed yet is code to the end; a closing fence is only one of its own kind.
        assert_eq!(weigh("```\nab\n~~~\n"), super::CODE + 2 * super::LINE + 5);
        let quoted = "> ```\n> ab\n> ```";
        assert!(weigh(quoted) >= super::CODE + super::LINE, "{}", weigh(quoted));
    }
}
