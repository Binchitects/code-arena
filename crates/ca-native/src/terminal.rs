//! The terminal, as VS Code's: the session's own shell (the driver's terminal on `ca-pty`, the very one the page
//! gets), its output understood by `alacritty_terminal`'s emulator and drawn by the app in the theme's terminal
//! colours, the keys sent as xterm's, the screen fitted to the panel. A window has several of them, each its own
//! emulator, listed at the panel's right when there are two or more; the mouse selects in the one shown.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use alacritty_terminal::event::{Event as TermEvent, EventListener as TermListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Processor, Rgb};
use floem::keyboard::{Key, Modifiers, NamedKey};
use serde_json::Value;

/// The native window's terminals are numbered from here, apart from the page's (which count from 1).
pub const FIRST_ID: u64 = 1001;

/// A run of cells drawn alike: its text, the column it begins at, its colours (0xRRGGBB, the background none when it is the terminal's
/// own), bold, italic, underlined, and whether it is in the selection (drawn over the selection's background).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Run {
    pub text: String,
    /// The column its first cell is in, and how many cells it takes (a wide character takes two).
    pub column: usize,
    pub cells: usize,
    pub fg: u32,
    pub bg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub selected: bool,
}

/// What the screen shows: its rows of runs, and where the caret is (none when hidden, or scrolled back); how many
/// lines scrolled off are kept, and how far back it is scrolled (for its scrollbar).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    pub rows: Vec<Vec<Run>>,
    pub cursor: Option<(usize, usize)>,
    pub history: usize,
    pub offset: usize,
}

/// A colour's relative luminance, as WCAG reckons it.
fn luminance(c: u32) -> f64 {
    let [_, r, g, b] = c.to_be_bytes();
    let l = |x: u8| {
        let v = x as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * l(r) + 0.7152 * l(g) + 0.0722 * l(b)
}

/// The contrast of two colours, from 1 (the same) to 21 (black on white).
pub fn contrast(a: u32, b: u32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// A text colour made lighter or darker, a tenth at a time, until it has the least contrast asked for on its
/// background, as VS Code's terminal does (lighter on a dark background, darker on a light one; the other way when
/// that way cannot reach it). A colour that has it already is kept.
pub fn contrasted(fg: u32, bg: u32, least: f64) -> u32 {
    if least <= 1.0 || contrast(fg, bg) >= least {
        return fg;
    }
    let toward = |to: u8| {
        let [_, r, g, b] = fg.to_be_bytes();
        let mut best = fg;
        for step in 1..=10 {
            let mix = |x: u8| (x as f64 + (to as f64 - x as f64) * step as f64 / 10.0).round() as u8;
            best = u32::from_be_bytes([0, mix(r), mix(g), mix(b)]);
            if contrast(best, bg) >= least {
                return (best, true);
            }
        }
        (best, false)
    };
    let dark = luminance(bg) < 0.5;
    let (first, second) = if dark { (255, 0) } else { (0, 255) };
    match toward(first) {
        (c, true) => c,
        (c, false) => match toward(second) {
            (other, true) => other,
            _ => c,
        },
    }
}

/// Where a terminal's link leads: a page of the web, or a file of the project at its place.
pub type Link = crate::citations::Target;

/// The address of the web in a line of output.
static ADDRESS: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r#"(?i)\b(?:https?://|mailto:)[^\s<>"'`]+"#).expect("an address"));

/// The links in a line of output: the addresses of the web, and the project's files with their line and column
/// (`src/app.rs:12:5`, `./src/app.rs`, or the path written from the project's folder, `/home/me/app/src/app.rs:12`).
/// Each with where it is in the line (bytes).
pub fn links(
    text: &str,
    files: &std::collections::HashSet<String>,
    folder: &str,
) -> Vec<(std::ops::Range<usize>, Link)> {
    let mut found: Vec<(std::ops::Range<usize>, Link)> = ADDRESS
        .find_iter(text)
        .map(|m| {
            let address = m.as_str().trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"']);
            (m.start()..m.start() + address.len(), Link::Web(address.to_string()))
        })
        .collect();
    // The project's folder written before a path is blanked out (as many bytes), so the path after it is read as
    // the project's; the link then takes the folder in.
    let prefix = format!("{}/", folder.trim_end_matches('/'));
    let blanked = if folder.is_empty() { text.to_string() } else { text.replace(&prefix, &" ".repeat(prefix.len())) };
    for (mut range, r) in crate::citations::find_refs(&blanked, files) {
        if range.start >= prefix.len() && text[..range.start].ends_with(&prefix) && !folder.is_empty() {
            range.start -= prefix.len();
        }
        if !found.iter().any(|(w, _)| w.start < range.end && range.start < w.end) {
            found.push((range, Link::File(r)));
        }
    }
    found.sort_by_key(|(r, _)| r.start);
    found
}

/// The theme's terminal colours: the 16 of ANSI, the foreground, the background, the caret; and the least contrast
/// text is drawn with on its background (`terminal.integrated.minimumContrastRatio`; 1 keeps the colours).
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub ansi: [u32; 16],
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub contrast: f64,
}

impl Palette {
    /// VS Code's own terminal colours, from the theme's `terminal.*` ids (VS Code's defaults where it has none).
    pub fn of(json: &Value, dark: bool) -> Palette {
        const NAMES: [&str; 16] = [
            "Black",
            "Red",
            "Green",
            "Yellow",
            "Blue",
            "Magenta",
            "Cyan",
            "White",
            "BrightBlack",
            "BrightRed",
            "BrightGreen",
            "BrightYellow",
            "BrightBlue",
            "BrightMagenta",
            "BrightCyan",
            "BrightWhite",
        ];
        const DARK: [u32; 16] = [
            0x000000, 0xCD3131, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC, 0x11A8CD, 0xE5E5E5, 0x666666, 0xF14C4C,
            0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB, 0xE5E5E5,
        ];
        const LIGHT: [u32; 16] = [
            0x000000, 0xCD3131, 0x00BC00, 0x949800, 0x0451A5, 0xBC05BC, 0x0598BC, 0x555555, 0x666666, 0xCD3131,
            0x14CE14, 0xB5BA00, 0x0451A5, 0xBC05BC, 0x0598BC, 0xA5A5A5,
        ];
        let c = &json["colors"];
        let get =
            |id: &str| c[id].as_str().and_then(crate::colors::hex).map(|x| u32::from_be_bytes([0, x.r, x.g, x.b]));
        let mut ansi = if dark { DARK } else { LIGHT };
        for (i, n) in NAMES.iter().enumerate() {
            if let Some(v) = get(&format!("terminal.ansi{n}")) {
                ansi[i] = v;
            }
        }
        let fg = get("terminal.foreground").unwrap_or(if dark { 0xCCCCCC } else { 0x333333 });
        let bg = get("terminal.background").or_else(|| get("panel.background")).unwrap_or(if dark {
            0x1E1E1E
        } else {
            0xFFFFFF
        });
        let cursor = get("terminalCursor.foreground").unwrap_or(fg);
        Palette { ansi, fg, bg, cursor, contrast: 1.0 }
    }

    fn rgb(r: Rgb) -> u32 {
        u32::from_be_bytes([0, r.r, r.g, r.b])
    }

    /// One of xterm's 256 colours: the 16, the 6×6×6 cube, the 24 greys.
    fn indexed(&self, i: u8) -> u32 {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let v = |n: u8| if n == 0 { 0 } else { 55 + 40 * n as u32 };
                let n = i - 16;
                (v(n / 36) << 16) | (v((n / 6) % 6) << 8) | v(n % 6)
            }
            _ => {
                let g = 8 + 10 * (i as u32 - 232);
                (g << 16) | (g << 8) | g
            }
        }
    }

    fn colour(&self, c: AnsiColor, term_colours: &alacritty_terminal::term::color::Colors) -> u32 {
        match c {
            AnsiColor::Spec(rgb) => Palette::rgb(rgb),
            AnsiColor::Indexed(i) => term_colours[i as usize].map(Palette::rgb).unwrap_or_else(|| self.indexed(i)),
            AnsiColor::Named(n) => {
                if let Some(set) = term_colours[n] {
                    return Palette::rgb(set);
                }
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.fg,
                    NamedColor::Background => self.bg,
                    NamedColor::Cursor => self.cursor,
                    NamedColor::DimForeground => dim(self.fg),
                    n if (n as usize) < 16 => self.ansi[n as usize],
                    n => {
                        // The dim ones (DimBlack…DimWhite) after the named.
                        let at = (n as usize).saturating_sub(NamedColor::DimBlack as usize).min(7);
                        dim(self.ansi[at])
                    }
                }
            }
        }
    }
}

fn dim(c: u32) -> u32 {
    let [_, r, g, b] = c.to_be_bytes();
    let d = |x: u8| (x as u32 * 2 / 3) as u8;
    u32::from_be_bytes([0, d(r), d(g), d(b)])
}

/// What the emulator asks to write back (an answer to a query of the program's, as where the caret is).
#[derive(Clone, Default)]
struct Answers(Rc<RefCell<Vec<String>>>);

impl TermListener for Answers {
    fn send_event(&self, e: TermEvent) {
        if let TermEvent::PtyWrite(s) = e {
            self.0.borrow_mut().push(s);
        }
    }
}

/// The most of a terminal's output held unread in one place (the inbox's joined message, an emulator's kept
/// output). The driver waits for the window long before that (`term_ack`); this bounds a window that fell silent to
/// the driver, or a terminal it does not pace.
pub const OUTPUT_MOST: usize = 8 * 1024 * 1024;

/// What starts the output kept after a cut: the colours and styles back to plain, as the cut may have dropped where
/// they were reset.
const PLAIN: &str = "\x1b[0m";

/// A terminal's output over `OUTPUT_MOST` cut to its last half, from a line's start, after `PLAIN`. The bytes of the
/// output that were let go (a cut leaves that much less of it, `PLAIN` aside); 0 when it was not over.
pub fn cap_output(text: &mut String) -> usize {
    if text.len() <= OUTPUT_MOST {
        return 0;
    }
    let mut from = text.len() - OUTPUT_MOST / 2;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let cut = text[from..].find('\n').map_or(from, |i| from + i + 1);
    let mut kept = String::with_capacity(PLAIN.len() + text.len() - cut);
    kept.push_str(PLAIN);
    kept.push_str(&text[cut..]);
    *text = kept;
    cut - PLAIN.len()
}

/// One terminal's emulator: the output fed in, its screen read out. Output can be kept (`pending`) to be fed a
/// slice at a time, a frame's worth. Read out again, only the rows the output changed are read (the emulator's
/// damage, and the caret's rows), unless something it does not count as damage changed them all: the selection,
/// the place scrolled back to, the size (`whole`). `rows_read` counts the rows read, for the tests.
pub struct Emulator {
    term: Term<Answers>,
    parser: Processor,
    answers: Answers,
    pending: String,
    /// How much of `pending` was fed already.
    fed: usize,
    whole: bool,
    selection: Option<SelectionRange>,
    pub rows_read: Cell<usize>,
}

impl Emulator {
    #[cfg(test)]
    pub fn new(columns: usize, lines: usize) -> Emulator {
        Emulator::keeping(columns, lines, 10_000)
    }

    /// An emulator that keeps as many lines of what scrolled off (`terminal.integrated.scrollback`).
    pub fn keeping(columns: usize, lines: usize, scrollback: usize) -> Emulator {
        let answers = Answers::default();
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Term::new(config, &TermSize::new(columns.max(2), lines.max(1)), answers.clone());
        Emulator {
            term,
            parser: Processor::new(),
            answers,
            pending: String::new(),
            fed: 0,
            whole: true,
            selection: None,
            rows_read: Cell::new(0),
        }
    }

    /// The program's output; what the emulator answers it, to be written back.
    pub fn feed(&mut self, text: &str) -> Vec<String> {
        self.parser.advance(&mut self.term, text.as_bytes());
        std::mem::take(&mut *self.answers.0.borrow_mut())
    }

    /// Output kept, to be fed later (`feed_kept`); past `OUTPUT_MOST`, its oldest part is let go (`cap_output`).
    /// What was let go, in the driver's bytes, for the window to say it is done with them.
    pub fn keep(&mut self, text: &str) -> usize {
        self.pending.push_str(text);
        if self.kept() <= OUTPUT_MOST {
            return 0;
        }
        self.pending.drain(..self.fed);
        self.fed = 0;
        cap_output(&mut self.pending)
    }

    /// How much output is kept (its bytes).
    pub fn kept(&self) -> usize {
        self.pending.len() - self.fed
    }

    /// Up to `most` bytes of the output kept fed (to the end of a character); what the emulator answers it.
    pub fn feed_kept(&mut self, most: usize) -> Vec<String> {
        let mut to = self.fed + most.min(self.kept());
        while !self.pending.is_char_boundary(to) {
            to += 1;
        }
        self.parser.advance(&mut self.term, &self.pending.as_bytes()[self.fed..to]);
        self.fed = to;
        // What was fed let go of once it is all, or most, of what is kept.
        if self.fed == self.pending.len() {
            self.pending.clear();
            self.fed = 0;
        } else if self.fed > self.pending.len() / 2 {
            self.pending.drain(..self.fed);
            self.fed = 0;
        }
        std::mem::take(&mut *self.answers.0.borrow_mut())
    }

    /// The lines kept of what scrolled off, changed (the oldest dropped when fewer).
    pub fn set_scrollback(&mut self, lines: usize) {
        self.term.set_options(Config { scrolling_history: lines, ..Config::default() });
        std::mem::take(&mut *self.answers.0.borrow_mut());
        self.whole = true;
    }

    /// A line of the screen as shown: its text, and the column each of its characters starts at (a wide one takes
    /// two).
    pub fn line_text(&self, line: usize) -> (String, Vec<usize>) {
        let (mut text, mut columns) = (String::new(), Vec::new());
        if line >= self.term.screen_lines() {
            return (text, columns);
        }
        let row = &self.term.grid()[Line(line as i32 - self.term.grid().display_offset() as i32)];
        for col in 0..self.term.columns() {
            let cell = &row[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(cell.c);
            columns.push(col);
        }
        (text, columns)
    }

    /// Scrolled to be as far back as `offset` lines (0: the end).
    pub fn scroll_to(&mut self, offset: usize) {
        let now = self.term.grid().display_offset() as i32;
        self.term.scroll_display(Scroll::Delta(offset.min(self.term.history_size()) as i32 - now));
        self.whole = true;
    }

    pub fn resize(&mut self, columns: usize, lines: usize) {
        self.term.resize(TermSize::new(columns.max(2), lines.max(1)));
        self.whole = true;
    }

    /// Back into what scrolled off (more lines up), or forward. Output that comes while it is scrolled back
    /// leaves the lines shown where they are (the emulator moves its offset with what scrolls off).
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
        self.whole = true;
    }

    /// To the end of the output; whether it was scrolled back.
    pub fn bottom(&mut self) -> bool {
        let back = self.term.grid().display_offset() != 0;
        self.term.scroll_display(Scroll::Bottom);
        self.whole |= back;
        back
    }

    /// A cell of the screen as shown (its row from the top, its column) in the emulator's own lines, which count
    /// what scrolled off as lines above 0. A place past the last column is the right side of the last cell.
    fn point(&self, line: usize, column: usize, side: Side) -> (Point, Side) {
        let l = line.min(self.term.screen_lines() - 1) as i32 - self.term.grid().display_offset() as i32;
        let last = self.term.columns() - 1;
        if column > last {
            (Point::new(Line(l), Column(last)), Side::Right)
        } else {
            (Point::new(Line(l), Column(column)), side)
        }
    }

    /// A selection begun at a cell: of cells (a drag), of the word there (a double-click), of its line (a triple).
    pub fn select(&mut self, kind: SelectionType, line: usize, column: usize, side: Side) {
        let (p, side) = self.point(line, column, side);
        self.term.selection = Some(Selection::new(kind, p, side));
        self.whole = true;
    }

    /// The selection taken as far as a cell.
    pub fn drag(&mut self, line: usize, column: usize, side: Side) {
        let (p, side) = self.point(line, column, side);
        if let Some(s) = &mut self.term.selection {
            s.update(p, side);
            self.whole = true;
        }
    }

    /// The text selected (none when nothing is: a click alone selects nothing).
    pub fn selected(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// Every line selected, what scrolled off too (VS Code's Select All).
    pub fn select_all(&mut self) {
        let grid = self.term.grid();
        let (top, bottom, last) = (grid.topmost_line(), grid.bottommost_line(), grid.last_column());
        let mut s = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
        s.update(Point::new(bottom, last), Side::Right);
        self.term.selection = Some(s);
        self.whole = true;
    }

    /// Whether some text is selected.
    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The selection dropped; whether there was one.
    pub fn deselect(&mut self) -> bool {
        let had = self.term.selection.take().is_some();
        self.whole |= had;
        had
    }

    /// VS Code's Terminal: Clear: what scrolled off and the lines of the screen are gone, the caret's line (the
    /// prompt) kept as the first. A program on the alternate screen (an editor, a pager) keeps its screen.
    pub fn clear(&mut self) {
        if self.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        self.whole = true;
        let at = self.term.grid().cursor.point;
        let (row, column) = (at.line.0.max(0) as usize, at.column.0);
        let mut text = String::new();
        // What is under the caret's line erased, the caret put back where it was.
        if row + 1 < self.term.screen_lines() {
            text.push_str(&format!("\x1b[{};1H\x1b[J\x1b[{};{}H", row + 2, row + 1, column + 1));
        }
        // The caret's line scrolled to the top and the caret with it, then what scrolled off dropped.
        if row > 0 {
            text.push_str(&format!("\x1b[{row}S\x1b[{row}A"));
        }
        text.push_str("\x1b[3J");
        self.feed(&text);
    }

    /// Every row read out at the next `screen_after` (the colours changed, or another terminal's screen was shown).
    pub fn read_whole(&mut self) {
        self.whole = true;
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// The whole screen read out (what `screen_after` must come to).
    #[cfg(test)]
    pub fn screen(&self, p: &Palette) -> Screen {
        let (cursor, selection) = self.caret_and_selection();
        let rows = (0..self.term.screen_lines()).map(|l| self.row(p, l, cursor, selection)).collect();
        self.screen_of(rows, cursor)
    }

    /// The screen read out again after `old` (this emulator's last, in the same colours): the rows the output
    /// changed since are read, the others kept; every row when something changed them all.
    pub fn screen_after(&mut self, p: &Palette, old: &Screen) -> Screen {
        let (cursor, selection) = self.caret_and_selection();
        let lines = self.term.screen_lines();
        // The selection is not the emulator's damage, and the emulator itself drops or moves it (output over it).
        let moved = std::mem::replace(&mut self.selection, selection) != selection;
        let whole = std::mem::replace(&mut self.whole, false) || moved || old.rows.len() != lines;
        let changed: Option<Vec<usize>> = match self.term.damage() {
            _ if whole => None,
            TermDamage::Full => None,
            TermDamage::Partial(d) => Some(d.map(|b| b.line).collect()),
        };
        self.term.reset_damage();
        let rows = match changed {
            None => (0..lines).map(|l| self.row(p, l, cursor, selection)).collect(),
            Some(mut changed) => {
                // The caret's rows, where it was and where it is: a caret shown or hidden splits a row otherwise.
                changed.extend(old.cursor.iter().chain(cursor.iter()).map(|c| c.0));
                changed.sort_unstable();
                changed.dedup();
                let mut rows = old.rows.clone();
                for l in changed.into_iter().filter(|l| *l < lines) {
                    rows[l] = self.row(p, l, cursor, selection);
                }
                rows
            }
        };
        self.screen_of(rows, cursor)
    }

    fn screen_of(&self, rows: Vec<Vec<Run>>, cursor: Option<(usize, usize)>) -> Screen {
        Screen { rows, cursor, history: self.term.history_size(), offset: self.term.grid().display_offset() }
    }

    /// Where the caret is drawn (none when hidden, or scrolled back), and the cells selected.
    fn caret_and_selection(&self) -> (Option<(usize, usize)>, Option<SelectionRange>) {
        let offset = self.term.grid().display_offset();
        let content = self.term.renderable_content();
        let cursor = (content.cursor.shape != CursorShape::Hidden && offset == 0)
            .then(|| (content.cursor.point.line.0.max(0) as usize, content.cursor.point.column.0));
        (cursor, self.term.selection.as_ref().and_then(|s| s.to_range(&self.term)))
    }

    /// A row of the screen as shown (`l` from the top), in runs of cells drawn alike.
    fn row(
        &self,
        p: &Palette,
        l: usize,
        cursor: Option<(usize, usize)>,
        selection: Option<SelectionRange>,
    ) -> Vec<Run> {
        self.rows_read.set(self.rows_read.get() + 1);
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        let colours = self.term.colors();
        // The last colours made to contrast, for the cells after them (most are drawn alike).
        let mut last_contrast: Option<(u32, u32, u32)> = None;
        let l = l as i32;
        {
            let row = &grid[Line(l - offset)];
            let mut runs: Vec<Run> = Vec::new();
            for col in 0..self.term.columns() {
                let cell = &row[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let (mut fg, mut bg) = (p.colour(cell.fg, colours), p.colour(cell.bg, colours));
                if cell.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.flags.contains(Flags::DIM) {
                    fg = dim(fg);
                }
                let bold = cell.flags.contains(Flags::BOLD);
                // Bold in one of the first 8 is drawn bright, as xterm (and VS Code) draw it.
                if bold
                    && let AnsiColor::Named(n) = cell.fg
                    && (n as usize) < 8
                {
                    fg = p.ansi[n as usize + 8];
                }
                if p.contrast > 1.0 {
                    fg = match last_contrast {
                        Some((f, b, c)) if (f, b) == (fg, bg) => c,
                        _ => {
                            let c = contrasted(fg, bg, p.contrast);
                            last_contrast = Some((fg, bg, c));
                            c
                        }
                    };
                }
                let ch = if cell.flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
                let cells = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let run = Run {
                    text: String::new(),
                    column: col,
                    cells,
                    fg,
                    bg: (bg != p.bg).then_some(bg),
                    bold,
                    italic: cell.flags.contains(Flags::ITALIC),
                    underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                    selected: selection.is_some_and(|s| s.contains(Point::new(Line(l - offset), Column(col)))),
                };
                // The caret's cell a run of its own, so it can be drawn over.
                let at_cursor = cursor == Some((l as usize, col));
                match runs.last_mut() {
                    Some(last)
                        if !at_cursor
                            && !last.text.is_empty()
                            && (last.fg, last.bg, last.bold, last.italic, last.underline, last.selected)
                                == (run.fg, run.bg, run.bold, run.italic, run.underline, run.selected)
                            && cursor != Some((l as usize, col.saturating_sub(1))) =>
                    {
                        last.text.push(ch);
                        last.cells += cells;
                    }
                    _ => runs.push(Run { text: ch.to_string(), ..run }),
                }
            }
            // Trailing blanks of the terminal's own background are not drawn.
            while runs.last().is_some_and(|r| r.bg.is_none() && !r.selected && r.text.trim().is_empty() && !r.underline)
                && cursor.is_none_or(|(cl, _)| cl != l as usize)
            {
                runs.pop();
            }
            runs
        }
    }
}

/// A key as xterm sends it (none: a key the terminal does not take, as Ctrl+Shift+C).
pub fn key_bytes(key: &Key, text: Option<&str>, m: Modifiers, mode: TermMode) -> Option<String> {
    let ctrl = m.contains(Modifiers::CONTROL);
    let alt = m.contains(Modifiers::ALT);
    let app = mode.contains(TermMode::APP_CURSOR);
    let arrow = |c: char| Some(if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") });
    let s = match key {
        Key::Named(NamedKey::Enter) => Some("\r".to_string()),
        Key::Named(NamedKey::Backspace) => Some(if ctrl { "\x08" } else { "\x7f" }.to_string()),
        Key::Named(NamedKey::Tab) => Some(if m.contains(Modifiers::SHIFT) { "\x1b[Z" } else { "\t" }.to_string()),
        Key::Named(NamedKey::Escape) => Some("\x1b".to_string()),
        Key::Named(NamedKey::ArrowUp) => arrow('A'),
        Key::Named(NamedKey::ArrowDown) => arrow('B'),
        Key::Named(NamedKey::ArrowRight) => arrow('C'),
        Key::Named(NamedKey::ArrowLeft) => arrow('D'),
        Key::Named(NamedKey::Home) => arrow('H'),
        Key::Named(NamedKey::End) => arrow('F'),
        Key::Named(NamedKey::Delete) => Some("\x1b[3~".to_string()),
        Key::Named(NamedKey::Insert) => Some("\x1b[2~".to_string()),
        Key::Named(NamedKey::PageUp) => Some("\x1b[5~".to_string()),
        Key::Named(NamedKey::PageDown) => Some("\x1b[6~".to_string()),
        Key::Named(NamedKey::Space) => Some(if ctrl { "\0" } else { " " }.to_string()),
        Key::Character(c) if ctrl && !m.contains(Modifiers::SHIFT) => {
            let ch = c.chars().next()?.to_ascii_lowercase();
            match ch {
                'a'..='z' => Some(((ch as u8 - b'a' + 1) as char).to_string()),
                '[' => Some("\x1b".into()),
                '\\' => Some("\x1c".into()),
                ']' => Some("\x1d".into()),
                _ => None,
            }
        }
        Key::Character(_) if ctrl => None,
        _ => text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_string),
    }?;
    Some(if alt && !s.starts_with('\x1b') { format!("\x1b{s}") } else { s })
}

/// What a right-click in the screen does (`terminal.integrated.rightClickBehavior`).
fn right_click(ui: Ui) -> String {
    settings::text(ui, "terminal.integrated.rightClickBehavior", None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        Palette::of(&serde_json::json!({"colors": {}}), true)
    }

    /// Output kept faster than it is fed (the driver not waiting for this window) stops at `OUTPUT_MOST`: its newest
    /// half is kept from a line's start, in plain colours, and what was let go is counted, so that what the window
    /// says it is done with comes to every byte it was sent.
    #[test]
    fn output_kept_past_the_most_lets_its_oldest_half_go_from_a_lines_start() {
        let mut e = Emulator::new(20, 2);
        let piece = format!("\x1b[31m{}\r\n", "é".repeat(500));
        let (mut sent, mut dropped, mut longest) = (0, 0, 0);
        for n in 0..10_000 {
            let text = format!("{n:05} {piece}");
            sent += text.len();
            dropped += e.keep(&text);
            longest = longest.max(e.kept());
            if n == 0 {
                e.feed_kept(10);
            }
        }
        assert!(longest <= OUTPUT_MOST, "{longest} kept");
        assert!(dropped > 0 && e.kept() > OUTPUT_MOST / 2 - piece.len(), "{dropped} let go, {} kept", e.kept());
        let kept = &e.pending[e.fed..];
        assert!(kept.starts_with("\x1b[0m") && kept.as_bytes()[4 + 5] == b' ', "{:?}", &kept[..20]);
        assert!(kept.ends_with(&format!("09999 {piece}")));
        // Fed to the end, the window has been done with every byte the driver sent.
        let mut fed = 10;
        while e.kept() > 0 {
            let before = e.kept();
            e.feed_kept(1024 * 1024);
            fed += before - e.kept();
        }
        assert_eq!(fed + dropped, sent);
    }

    #[test]
    fn text_is_made_to_contrast_with_its_background_as_much_as_asked() {
        // Dark blue on VS Code's dark background is under 4.5: it is made lighter until it is not.
        let (fg, bg) = (0x0451A5, 0x1E1E1E);
        assert!(contrast(fg, bg) < 4.5);
        let c = contrasted(fg, bg, 4.5);
        assert!(contrast(c, bg) >= 4.5 && c != fg, "{c:06x}");
        // On a light background a pale colour is made darker; one with enough contrast, or a ratio of 1, is kept.
        let pale = contrasted(0xE5E5E5, 0xFFFFFF, 4.5);
        assert!(luminance(pale) < luminance(0xE5E5E5) && contrast(pale, 0xFFFFFF) >= 4.5);
        assert_eq!(contrasted(0xCCCCCC, bg, 4.5), 0xCCCCCC);
        assert_eq!(contrasted(fg, bg, 1.0), fg);
        assert!((contrast(0, 0xFFFFFF) - 21.0).abs() < 0.01);
        let mut p = palette();
        p.contrast = 4.5;
        let mut e = Emulator::new(20, 2);
        e.feed("\x1b[34mblue");
        assert_ne!(e.screen(&p).rows[0][0].fg, palette().ansi[4]);
    }

    #[test]
    fn addresses_and_the_projects_files_in_output_are_links() {
        let files: std::collections::HashSet<String> = ["src/main.rs", "README.md"].map(String::from).into();
        let line =
            "error --> src/main.rs:12:5 see https://doc.rust-lang.org/E0308.html. /home/me/app/README.md:3 x.rs:1";
        let found = links(line, &files, "/home/me/app");
        let at: Vec<(&str, Link)> = found.iter().map(|(r, l)| (&line[r.clone()], l.clone())).collect();
        let file = |path: &str, line: usize, column: Option<usize>| {
            Link::File(crate::citations::Ref { path: path.into(), line: Some(line), end: None, column })
        };
        assert_eq!(
            at,
            [
                ("src/main.rs:12:5", file("src/main.rs", 12, Some(5))),
                ("https://doc.rust-lang.org/E0308.html", Link::Web("https://doc.rust-lang.org/E0308.html".into())),
                ("/home/me/app/README.md:3", file("README.md", 3, None)),
            ]
        );
        assert!(links("./src/main.rs", &files, "").iter().any(|(r, _)| *r == (0..13)));
    }

    #[test]
    fn a_line_is_read_with_its_columns_and_the_scrollback_is_kept_as_set() {
        let mut e = Emulator::keeping(10, 2, 3);
        e.feed("a界b");
        let (text, columns) = e.line_text(0);
        assert_eq!(text.trim_end(), "a界b");
        assert_eq!(&columns[..3], [0, 1, 3]);
        e.feed("\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6");
        let s = e.screen(&palette());
        assert_eq!((s.history, s.offset), (3, 0));
        e.scroll_to(2);
        assert_eq!(e.screen(&palette()).offset, 2);
        e.set_scrollback(1);
        assert_eq!(e.screen(&palette()).history, 1);
    }

    #[test]
    fn output_is_drawn_in_its_colours_and_the_caret_where_it_is() {
        let mut e = Emulator::new(20, 3);
        e.feed("ok \x1b[31mred\x1b[0m\r\n$ ");
        let s = e.screen(&palette());
        let first: Vec<_> = s.rows[0].iter().map(|r| (r.text.as_str(), r.fg)).collect();
        assert_eq!(first, [("ok ", 0xCCCCCC), ("red", 0xCD3131)]);
        assert_eq!(s.cursor, Some((1, 2)));
        assert_eq!(s.rows[1][0].text, "$ ");
    }

    #[test]
    fn a_program_asking_where_the_caret_is_gets_its_answer() {
        let mut e = Emulator::new(20, 3);
        assert_eq!(e.feed("ab\x1b[6n"), ["\x1b[1;3R"]);
    }

    #[test]
    fn keys_as_xterm_sends_them() {
        let none = Modifiers::empty();
        let k = |c: &str| Key::Character(c.into());
        assert_eq!(key_bytes(&k("c"), Some("c"), Modifiers::CONTROL, TermMode::empty()).as_deref(), Some("\x03"));
        assert_eq!(key_bytes(&Key::Named(NamedKey::ArrowUp), None, none, TermMode::empty()).as_deref(), Some("\x1b[A"));
        assert_eq!(
            key_bytes(&Key::Named(NamedKey::ArrowUp), None, none, TermMode::APP_CURSOR).as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(key_bytes(&k("C"), Some("C"), Modifiers::CONTROL | Modifiers::SHIFT, TermMode::empty()), None);
        assert_eq!(key_bytes(&k("é"), Some("é"), none, TermMode::empty()).as_deref(), Some("é"));
    }

    fn text(s: &Screen, row: usize) -> String {
        s.rows[row].iter().map(|r| r.text.as_str()).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn a_drag_selects_cells_a_double_click_a_word_and_both_are_drawn_selected() {
        let mut e = Emulator::new(20, 3);
        e.feed("cargo build --all\r\nnext");
        assert_eq!(e.selected(), None);
        // A click alone selects nothing.
        e.select(SelectionType::Simple, 0, 2, Side::Left);
        assert_eq!(e.selected(), None);
        e.drag(0, 7, Side::Right);
        assert_eq!(e.selected().as_deref(), Some("rgo bu"));
        let s = e.screen(&palette());
        let first: Vec<_> = s.rows[0].iter().map(|r| (r.text.trim_end(), r.selected)).collect();
        assert_eq!(first, [("ca", false), ("rgo bu", true), ("ild --all", false)]);
        // Over two lines, the first to its end.
        e.drag(1, 1, Side::Right);
        assert_eq!(e.selected().as_deref(), Some("rgo build --all\nne"));
        e.select(SelectionType::Semantic, 0, 8, Side::Left);
        assert_eq!(e.selected().as_deref(), Some("build"));
        e.select(SelectionType::Lines, 1, 0, Side::Left);
        assert_eq!(e.selected().as_deref(), Some("next\n"));
        assert!(e.deselect());
        assert!(e.screen(&palette()).rows.iter().flatten().all(|r| !r.selected));
    }

    /// A screen read out again from the rows the output changed is the screen read out whole, whatever the output
    /// did: lines printed, the caret hidden and shown, a selection the output wrote over, scrolled back, a size,
    /// the alternate screen; and an echo at the prompt reads one row.
    #[test]
    fn a_screen_read_out_again_from_its_changed_rows_is_the_whole_screen() {
        let p = palette();
        let mut e = Emulator::new(20, 6);
        let mut old = e.screen_after(&p, &Screen::default());
        let mut step = |e: &mut Emulator, what: &str, f: &dyn Fn(&mut Emulator)| {
            f(e);
            let again = e.screen_after(&p, &old);
            assert_eq!(again, e.screen(&p), "after {what}");
            old = again;
        };
        step(&mut e, "lines", &|e| {
            e.feed("one\r\ntwo\r\n\x1b[31mthree\x1b[0m\r\n$ ");
        });
        let read = e.rows_read.get();
        step(&mut e, "an echo", &|e| {
            e.feed("l");
        });
        assert_eq!(e.rows_read.get() - read, 1 + 6, "the echo's row, and the whole screen to compare");
        step(&mut e, "the caret hidden", &|e| {
            e.feed("\x1b[?25l");
        });
        step(&mut e, "the caret shown", &|e| {
            e.feed("\x1b[?25h");
        });
        step(&mut e, "a selection", &|e| {
            e.select(SelectionType::Simple, 0, 1, Side::Left);
            e.drag(2, 3, Side::Right);
        });
        step(&mut e, "a line erased in the selection", &|e| {
            e.feed("\x1b7\x1b[2;1H\x1b[2K\x1b8");
        });
        step(&mut e, "output over the selection", &|e| {
            e.feed("\x1b7\x1b[1;1Hxx\x1b8");
        });
        step(&mut e, "lines that scroll", &|e| {
            for i in 0..10 {
                e.feed(&format!("line {i}\r\n"));
            }
        });
        step(&mut e, "scrolled back", &|e| e.scroll(3));
        step(&mut e, "output while scrolled back", &|e| {
            e.feed("more\r\n");
        });
        step(&mut e, "to the end", &|e| {
            e.bottom();
        });
        step(&mut e, "a size", &|e| e.resize(30, 8));
        step(&mut e, "the alternate screen", &|e| {
            e.feed("\x1b[?1049h\x1b[Htop");
        });
        step(&mut e, "back from it", &|e| {
            e.feed("\x1b[?1049l");
        });
        step(&mut e, "cleared", &|e| e.clear());
        // A wide character takes two cells: the run after it begins two columns on.
        step(&mut e, "wide characters", &|e| {
            e.feed("\x1b[2J\x1b[H\u{4e2d}\u{6587}\x1b[31mx\x1b[0m");
        });
        let row = &old.rows[0];
        assert_eq!((row[0].text.as_str(), row[0].column, row[0].cells), ("\u{4e2d}\u{6587}", 0, 4));
        assert_eq!((row[1].text.as_str(), row[1].column, row[1].cells), ("x", 4, 1));
    }

    #[test]
    fn output_that_streams_leaves_what_was_scrolled_back_to_where_it_is() {
        let mut e = Emulator::new(20, 4);
        for i in 0..20 {
            e.feed(&format!("line {i}\r\n"));
        }
        e.scroll(5);
        let before = e.screen(&palette());
        assert_eq!(before.cursor, None);
        let top = text(&before, 0);
        for i in 20..60 {
            e.feed(&format!("line {i}\r\n"));
        }
        let after = e.screen(&palette());
        assert_eq!(text(&after, 0), top);
        assert_eq!(after.rows, before.rows);
        assert!(e.bottom());
        assert_eq!(text(&e.screen(&palette()), 2), "line 59");
    }

    #[test]
    fn a_selection_follows_its_text_as_the_output_scrolls() {
        let mut e = Emulator::new(20, 4);
        e.feed("one\r\ntwo\r\n");
        e.select(SelectionType::Semantic, 1, 1, Side::Left);
        e.feed("three\r\nfour\r\nfive\r\n");
        assert_eq!(e.selected().as_deref(), Some("two"));
    }

    #[test]
    fn clear_keeps_the_prompt_and_drops_the_rest() {
        let mut e = Emulator::new(20, 4);
        for i in 0..10 {
            e.feed(&format!("line {i}\r\n"));
        }
        e.feed("$ ls");
        e.scroll(3);
        e.clear();
        let s = e.screen(&palette());
        assert_eq!(text(&s, 0), "$ ls");
        assert!((1..4).all(|r| text(&s, r).is_empty()));
        assert_eq!(s.cursor, Some((0, 4)));
        // Nothing is left to scroll back to.
        e.scroll(5);
        assert_eq!(text(&e.screen(&palette()), 0), "$ ls");
        // The prompt on the first line, with output under it (a program drew below the caret).
        let mut e = Emulator::new(20, 4);
        e.feed("$ \x1b7\r\nunder\x1b8");
        e.clear();
        let s = e.screen(&palette());
        assert_eq!((text(&s, 0), text(&s, 1), s.cursor), ("$".to_string(), String::new(), Some((0, 2))));
    }

    #[test]
    fn an_ended_line_goes_under_the_rows_the_output_took() {
        let mut e = Emulator::new(20, 6);
        assert_eq!(used_rows(&e.screen(&palette())), 0);
        e.feed("hello\r\n\r\nworld\r\n   ");
        assert_eq!(used_rows(&e.screen(&palette())), 3, "blank rows and spaces after the text are not counted");
    }

    /// What a redraw costs: the screen of a 200×60 terminal full of coloured text read out, as each output and
    /// each move of a drag reads it. Printed (`--nocapture`); what is held is its work, not a clock (which a busy
    /// machine slows): the cells of a colour go into one run, a text made for each run and not for each cell.
    #[test]
    fn the_screen_of_a_large_terminal_is_read_out_fast() {
        let mut e = Emulator::new(200, 60);
        for l in 0..200 {
            let mut line = String::new();
            for w in 0..40 {
                line.push_str(&format!("\x1b[{}mw{:03} ", 31 + (l + w) % 7, w));
            }
            e.feed(&format!("{line}\r\n"));
        }
        e.select(SelectionType::Simple, 5, 10, Side::Left);
        e.drag(40, 100, Side::Right);
        let p = palette();
        let rounds = 200;
        let from = std::time::Instant::now();
        let mut runs = 0;
        for _ in 0..rounds {
            runs += e.screen(&p).rows.iter().map(Vec::len).sum::<usize>();
        }
        let each = from.elapsed() / rounds;
        let runs = runs / rounds as usize;
        println!("screen() of 200x60, {runs} runs: {each:?}");
        // 60 rows of 40 words, each word its own colour: a run each, and one more where the selection begins and
        // where it ends (12 000 cells).
        assert!(runs <= 60 * 40 + 2, "{runs} runs");
    }

    #[test]
    fn xterms_256_colours() {
        let p = palette();
        assert_eq!(p.indexed(196), 0xFF0000);
        assert_eq!(p.indexed(232), 0x080808);
        assert_eq!(p.indexed(1), 0xCD3131);
    }
}

// ---- The view, and what keeps the terminals while the panel shows another view. ----

use floem::context::PaintCx;
use floem::event::{Event, EventListener, EventPropagation};
use floem::kurbo::Rect;
use floem::peniko::Color;
use floem::reactive::{
    Memo, RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_rw_signal,
};
use floem::style::CursorStyle;
use floem::text::{Attrs, AttrsList, FamilyOwned, LineHeightValue, TextLayout};
use floem::views::{Decorators, container, dyn_stack, empty, h_stack, label, v_stack};
use floem::{IntoView, View, ViewId};
use floem_renderer::Renderer;
use serde_json::json;

use crate::icons::icon;
use crate::layout::View as Part;
use crate::settings;
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, action};

/// The room around the screen: 10 px at each side, 2 px above.
const PAD_X: f64 = 10.0;
const PAD_TOP: f64 = 2.0;
/// An action with its words under the pointer.
fn tip(v: impl IntoView + 'static, words: &'static str) -> impl IntoView {
    crate::widgets::tip::tooltip(v, move || label(move || words))
}

/// VS Code's terminal tabs list: 120 px wide, its rows 22 px high.
const TABS: f64 = 120.0;
const TAB: f64 = 22.0;
/// The room kept at the right for the scrollbar, VS Code's terminal's: its slider and the space beside it.
const SCROLLBAR: f64 = crate::workbench::SCROLLBAR + crate::workbench::SCROLLBAR_INSET;
/// The size a terminal starts at when the panel has not been laid out yet (it is fitted once it is).
const UNFITTED: (usize, usize) = (80, 24);
/// How long the caret is shown, then hidden, while it blinks.
const BLINK_MS: u64 = 600;

/// The caret's shape (`terminal.integrated.cursorStyle`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Caret {
    Block,
    Line,
    Underline,
}

/// How the terminals are drawn, from the `terminal.integrated.*` settings: the font, the line's height in pixels,
/// the caret, the lines kept, the least contrast.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: String,
    pub size: f64,
    pub line: f64,
    pub caret: Caret,
    pub blink: bool,
    pub scrollback: usize,
    pub contrast: f64,
}

impl Look {
    /// Made from the settings' values (the font's family empty: the editor's monospace one); the line is the font's
    /// size times 1.2 times `lineHeight`, so VS Code's 14 px is 17 px high.
    pub fn of(
        family: &str,
        size: f64,
        line_height: f64,
        caret: &str,
        blink: bool,
        scrollback: f64,
        contrast: f64,
    ) -> Look {
        let size = if size > 0.0 { size.clamp(6.0, 100.0) } else { 14.0 };
        Look {
            family: if family.trim().is_empty() { MONO_FONT.to_string() } else { family.trim().to_string() },
            size,
            line: (size * 1.2 * line_height.max(1.0)).round(),
            caret: match caret {
                "line" => Caret::Line,
                "underline" => Caret::Underline,
                _ => Caret::Block,
            },
            blink,
            scrollback: scrollback.max(0.0) as usize,
            contrast: contrast.clamp(1.0, 21.0),
        }
    }

    /// The settings read (followed).
    fn read(ui: Ui) -> Look {
        Look::of(
            &settings::text(ui, "terminal.integrated.fontFamily", None),
            settings::number(ui, "terminal.integrated.fontSize", None),
            settings::number(ui, "terminal.integrated.lineHeight", None),
            &settings::text(ui, "terminal.integrated.cursorStyle", None),
            settings::flag(ui, "terminal.integrated.cursorBlinking", None),
            settings::number(ui, "terminal.integrated.scrollback", None),
            settings::number(ui, "terminal.integrated.minimumContrastRatio", None),
        )
    }
}

/// What the terminal panel keeps for a window: how it is drawn (told only when a setting of it changes), the size
/// its screen was laid out at, the link under the pointer (its line, its first column and the one after its last),
/// whether the blinking caret is shown, and whether the session was asked for its terminals (after `behind`).
/// Output is fed and drawn a turn of the window's loop at a time: `due` says a turn is asked for (`flush`), `drawn`
/// which terminal the screen was last read out of (another one's is read out whole). For the tests: `flushes`
/// counts the turns, `fed` is what the last one fed (its bytes), `redraws` counts the screens read out.
#[derive(Clone, Copy)]
pub struct Panel {
    pub look: Memo<Look>,
    rect: RwSignal<(f64, f64)>,
    hover: RwSignal<Option<(usize, usize, usize)>>,
    blink: RwSignal<bool>,
    asked: RwSignal<bool>,
    due: RwSignal<bool>,
    drawn: RwSignal<Option<u64>>,
    flushes: RwSignal<usize>,
    fed: RwSignal<usize>,
    redraws: RwSignal<usize>,
}

impl crate::ext::State for Panel {
    fn new(ui: Ui) -> Self {
        Panel {
            look: ui.scope.create_memo(move |_| Look::read(ui)),
            rect: ui.scope.create_rw_signal((0.0, 0.0)),
            hover: ui.scope.create_rw_signal(None),
            blink: ui.scope.create_rw_signal(true),
            asked: ui.scope.create_rw_signal(false),
            due: ui.scope.create_rw_signal(false),
            drawn: ui.scope.create_rw_signal(None),
            flushes: ui.scope.create_rw_signal(0),
            fed: ui.scope.create_rw_signal(0),
            redraws: ui.scope.create_rw_signal(0),
        }
    }
}

fn look(ui: Ui) -> Look {
    ui.state::<Panel>().look.get_untracked()
}

thread_local! {
    /// The window's emulators, by their terminals' numbers.
    static EMULATORS: RefCell<HashMap<u64, Emulator>> = RefCell::new(HashMap::new());
    /// A cell's width for a font (its family and size).
    static CELL_WIDTH: RefCell<(String, f64, f64)> = const { RefCell::new((String::new(), 0.0, 0.0)) };
    /// The theme's terminal colours, read from it once (a redraw is not to read the theme again).
    static PALETTE: RefCell<Option<Palette>> = const { RefCell::new(None) };
}

/// How wide a cell of the terminal's font is.
fn cell_width(look: &Look) -> f64 {
    CELL_WIDTH.with(|w| {
        let mut w = w.borrow_mut();
        if w.0 != look.family || w.1 != look.size {
            let family: Vec<floem::text::FamilyOwned> = floem::text::FamilyOwned::parse_list(&look.family).collect();
            let mut l = floem::text::TextLayout::new();
            let attrs = floem::text::Attrs::new().family(&family).font_size(look.size as f32);
            l.set_text(&"M".repeat(40), floem::text::AttrsList::new(attrs));
            *w = (look.family.clone(), look.size, (l.size().width / 40.0).max(1.0));
        }
        w.2
    })
}

/// The state of the terminal the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// None yet (the first starts when the panel first shows, at its size), or every one was killed.
    None,
    Running(u64),
    /// The shell ended, with its code; a key starts another in its place.
    Ended(u64, Option<i64>),
}

/// A terminal of the window's, as its row in the tabs list shows it: its number, its name (the shell's with its
/// number, "bash 2", or what the session started it for, "Task - build"), and how it ended once it has (with its
/// code, when it gave one).
#[derive(Clone, Debug, PartialEq)]
pub struct Shell {
    pub id: u64,
    pub name: String,
    pub ended: Option<Option<i64>>,
}

impl Shell {
    fn state(&self) -> State {
        match self.ended {
            None => State::Running(self.id),
            Some(code) => State::Ended(self.id, code),
        }
    }

    /// Its tab's words: its name, and "(ended)" once it has.
    pub fn title(&self) -> String {
        if self.ended.is_some() { format!("{} (ended)", self.name) } else { self.name.clone() }
    }
}

/// What a terminal of the window's is called: the shell's name, as VS Code's ("bash", "zsh"), as the session says
/// it, with the terminal's number.
fn shell_name(ui: Ui, id: u64) -> String {
    let s = ui.shell.get_untracked();
    let s = if s.is_empty() { "bash".to_string() } else { s };
    format!("{s} {}", id + 1 - FIRST_ID)
}

/// The rows a screen's text takes: up to its last row with more than spaces.
pub fn used_rows(s: &Screen) -> usize {
    s.rows.iter().rposition(|r| r.iter().any(|run| !run.text.trim().is_empty())).map_or(0, |i| i + 1)
}

/// The panel's line for a terminal the session started (a task's) once its program has ended, as VS Code's: the
/// exit code only when the program failed.
pub fn task_ended_text(code: Option<i64>) -> String {
    let reuse = "Terminal will be reused by tasks, press any key to close it.";
    match code {
        Some(0) => reuse.to_string(),
        Some(code) => format!("The terminal process terminated with exit code: {code}. {reuse}"),
        None => format!("The terminal process terminated. {reuse}"),
    }
}

/// What the panel says of a terminal that ended.
pub fn ended_text(code: Option<i64>) -> String {
    match code {
        Some(code) => format!("The shell ended with exit code {code}. Press any key to start a new one."),
        None => "The shell ended. Press any key to start a new one.".to_string(),
    }
}

fn palette(ui: Ui) -> Palette {
    PALETTE.with(|p| {
        p.borrow_mut()
            .get_or_insert_with(|| {
                let mut p = Palette::of(&ui.theme_json(), ui.colors.get_untracked().dark);
                p.contrast = look(ui).contrast;
                p
            })
            .clone()
    })
}

/// The terminal the panel shows.
fn shown(ui: Ui) -> Option<u64> {
    match ui.term.get_untracked() {
        State::None => None,
        State::Running(n) | State::Ended(n, _) => Some(n),
    }
}

/// Something done with a terminal's emulator (none: the window has no such terminal).
fn with<R>(id: u64, f: impl FnOnce(&mut Emulator) -> R) -> Option<R> {
    EMULATORS.with(|e| e.borrow_mut().get_mut(&id).map(f))
}

/// The size a new terminal starts at: the panel's, once it has been laid out.
fn size(ui: Ui) -> (usize, usize) {
    match ui.term_size.get_untracked() {
        (0, _) | (_, 0) => UNFITTED,
        size => size,
    }
}

/// Output of a terminal of the window's (others are the page's, or one that was killed, and not drawn here): kept,
/// and fed at the next turn of the window's loop, a frame's worth at a time (`flush`).
pub fn output(ui: Ui, id: u64, text: &str, send: &Send) {
    let Some(dropped) = with(id, |em| em.keep(text)) else {
        return;
    };
    if dropped > 0 {
        ack(send, id, dropped);
    }
    soon(ui, send);
}

/// The driver told that the window is done with `bytes` of a terminal's output (drew them, or let them go), so it
/// reads on: it waits while much is still ahead of the window (`ide_files.rs`'s flow control).
fn ack(send: &Send, id: u64, bytes: usize) {
    send(json!({"type": "term_ack", "id": id, "bytes": bytes}));
}

/// How much of the output kept a turn of the window's loop feeds, at most: slices of `SLICE` bytes until `BUDGET`
/// has gone, as xterm.js (VS Code's terminal) writes for a while each frame, and never more than `MOST`. A key
/// typed while a program floods the terminal (`yes`) waits a turn at most, not for the flood to be read.
const SLICE: usize = 16 * 1024;
const BUDGET: std::time::Duration = std::time::Duration::from_millis(8);
const MOST: usize = 1024 * 1024;

/// The output kept fed at the next turn of the window's loop, once for all that comes before it (a program that
/// prints fast sends hundreds of pieces a second).
fn soon(ui: Ui, send: &Send) {
    let due = ui.state::<Panel>().due;
    if due.get_untracked() {
        return;
    }
    due.set(true);
    let send = send.clone();
    floem::action::exec_after(std::time::Duration::ZERO, move |_| {
        if due.try_get_untracked() == Some(true) {
            flush(ui, &send);
        }
    });
}

/// A turn's worth of the output kept fed, the terminal shown first, what the emulators answer sent; the screen
/// read out once if the one shown changed; another turn asked for while output is still kept.
fn flush(ui: Ui, send: &Send) {
    let panel = ui.state::<Panel>();
    panel.due.set(false);
    panel.flushes.update(|n| *n += 1);
    let shown = shown(ui);
    let mut ids: Vec<u64> =
        EMULATORS.with(|e| e.borrow().iter().filter(|(_, em)| em.kept() > 0).map(|(id, _)| *id).collect());
    ids.sort_by_key(|id| (Some(*id) != shown, *id));
    let from = std::time::Instant::now();
    let (mut fed, mut drawn) = (0, false);
    for id in ids {
        let at = fed;
        while fed < MOST && (fed == 0 || from.elapsed() < BUDGET) {
            let Some((answers, n)) = with(id, |em| {
                let before = em.kept();
                let answers = em.feed_kept(SLICE.min(MOST - fed));
                (answers, before - em.kept())
            }) else {
                break;
            };
            for a in answers {
                send(json!({"type": "term_in", "id": id, "data": a}));
            }
            if n == 0 {
                break;
            }
            fed += n;
            drawn |= Some(id) == shown;
        }
        // Once a turn for each terminal fed, so the driver reads on (a flood's acknowledgements come a frame apart).
        if fed > at {
            ack(send, id, fed - at);
        }
    }
    panel.fed.update(|f| *f = fed);
    if drawn {
        redraw(ui);
    }
    if EMULATORS.with(|e| e.borrow().values().any(|em| em.kept() > 0)) {
        soon(ui, send);
    }
}

pub fn ended(ui: Ui, id: u64, code: Option<i64>) {
    if !ui.terms.with_untracked(|l| l.iter().any(|s| s.id == id && s.ended.is_none())) {
        return;
    }
    ui.terms.update(|l| {
        if let Some(s) = l.iter_mut().find(|s| s.id == id) {
            s.ended = Some(code);
        }
    });
    if shown(ui) == Some(id) {
        ui.term.set(State::Ended(id, code));
    }
}

/// The screen of the terminal shown, read out again: only the rows its output changed, when the screen drawn is
/// of the same terminal (the rows that did not change are not drawn again).
fn redraw(ui: Ui) {
    let panel = ui.state::<Panel>();
    panel.redraws.update(|n| *n += 1);
    let p = palette(ui);
    let id = shown(ui);
    let again = id.is_some() && panel.drawn.get_untracked() == id;
    let s = id
        .and_then(|id| {
            ui.term_screen.with_untracked(|old| {
                with(id, |em| {
                    if !again {
                        em.read_whole();
                    }
                    em.screen_after(&p, old)
                })
            })
        })
        .unwrap_or_default();
    if panel.drawn.get_untracked() != id {
        panel.drawn.set(id);
    }
    if ui.term_screen.with_untracked(|old| *old != s) {
        ui.term_screen.set(s);
    }
}

/// A shell started at the panel's size and shown, last in the list or in the place of one that ended (another
/// number each time, so an old one's last output is not taken).
fn open(ui: Ui, send: &Send, over: Option<u64>) {
    let id = ui.term_next.get_untracked();
    ui.term_next.set(id + 1);
    let (columns, lines) = size(ui);
    EMULATORS.with(|e| {
        let mut e = e.borrow_mut();
        if let Some(old) = over {
            e.remove(&old);
        }
        e.insert(id, Emulator::keeping(columns, lines, look(ui).scrollback));
    });
    if let Some(old) = over {
        send(json!({"type": "term_close", "id": old}));
    }
    let shell = Shell { id, name: shell_name(ui, id), ended: None };
    ui.terms.update(|l| match over.and_then(|old| l.iter().position(|s| s.id == old)) {
        Some(at) => l[at] = shell,
        None => l.push(shell),
    });
    ui.term.set(State::Running(id));
    send(json!({"type": "term_open", "id": id, "cols": columns, "rows": lines}));
    redraw(ui);
}

/// A terminal the session started itself (a task, a run, a debuggee), shown at once in the panel and fitted to it.
fn started(ui: Ui, send: &Send, id: u64, title: &str) {
    if ui.terms.with_untracked(|l| l.iter().any(|s| s.id == id)) {
        return;
    }
    let (columns, lines) = size(ui);
    EMULATORS.with(|e| e.borrow_mut().insert(id, Emulator::keeping(columns, lines, look(ui).scrollback)));
    let name = if title.trim().is_empty() { format!("Terminal {id}") } else { title.trim().to_string() };
    ui.terms.update(|l| l.push(Shell { id, name, ended: None }));
    send(json!({"type": "term_resize", "id": id, "cols": columns, "rows": lines}));
    ui.reveal(Part::Terminal);
    show(ui, id);
}

/// The session's terminals, as it lists them after the window fell behind its messages: each of the window's
/// drawn again from what it last showed, one that ended meanwhile said to have, one the session started taken up.
fn reattach(ui: Ui, send: &Send, list: &[Value]) {
    let (columns, lines) = size(ui);
    let scrollback = look(ui).scrollback;
    for t in list {
        let id = t["id"].as_u64().unwrap_or(0);
        let ours = ui.terms.with_untracked(|l| l.iter().any(|s| s.id == id && s.ended.is_none()));
        if !ours {
            if let Some(title) = t["title"].as_str().filter(|_| id >= FIRST_DRIVER_TERM) {
                started(ui, send, id, title);
            } else {
                continue;
            }
        }
        // The answers to what the screen once asked were given then: not typed into the shell again.
        let mut em = Emulator::keeping(columns, lines, scrollback);
        em.feed(t["screen"].as_str().unwrap_or(""));
        EMULATORS.with(|e| e.borrow_mut().insert(id, em));
    }
    let listed: Vec<u64> = list.iter().filter_map(|t| t["id"].as_u64()).collect();
    for s in ui.terms.get_untracked() {
        if s.ended.is_none() && !listed.contains(&s.id) {
            ended(ui, s.id, None);
        }
    }
    redraw(ui);
}

/// The numbers the session gives the terminals it starts, from here (the windows' own are below).
pub const FIRST_DRIVER_TERM: u64 = 1_000_000;

/// VS Code's New Terminal (Ctrl+Shift+`): another shell, shown and given the keys.
pub fn new_terminal(ui: Ui, send: &Send) {
    open(ui, send, None);
    ui.term_focus.update(|n| *n += 1);
}

/// A shell block of the chat run (Run on its bar): a new terminal in the working folder, shown and given the keys,
/// its lines typed into it with Enter after each. Always a new one, whose shell is at its prompt: never a terminal
/// that may be running a program, which would read the lines as its input. Only ever on the person's press.
pub fn run_text(ui: Ui, send: &Send, text: &str) {
    open(ui, send, None);
    ui.reveal(Part::Terminal);
    ui.term_focus.update(|n| *n += 1);
    if let State::Running(id) = ui.term.get_untracked() {
        send(json!({"type": "term_in", "id": id, "data": typed_lines(text)}));
    }
}

/// A block's lines as typed into a shell: each ended with Enter (a carriage return), trailing blank lines left out.
/// A line break of any kind is one Enter; no other control character is typed (an escape, a bell, a delete, Ctrl+C
/// or Ctrl+D, C1's), as those would be keys to the shell or to a program it ran, not text. Tabs stay.
pub fn typed_lines(text: &str) -> String {
    let lines: Vec<String> = text
        .replace("\r\n", "\n")
        .split(['\n', '\r'])
        .map(|l| l.chars().filter(|c| *c == '\t' || !c.is_control()).collect())
        .collect();
    let end = lines.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
    format!("{}\r", lines[..end].join("\r"))
}

/// A terminal of the list shown in the panel, and given the keys.
fn show(ui: Ui, id: u64) {
    let Some(state) = ui.terms.with_untracked(|l| l.iter().find(|s| s.id == id).map(Shell::state)) else { return };
    ui.term.set(state);
    redraw(ui);
    ui.term_focus.update(|n| *n += 1);
}

/// VS Code's Kill Terminal: the terminal shown is closed, and the one after it (or the last) shown.
pub fn kill(ui: Ui, send: &Send) {
    if let Some(id) = shown(ui) {
        close(ui, send, id);
    }
}

fn close(ui: Ui, send: &Send, id: u64) {
    let Some(at) = ui.terms.with_untracked(|l| l.iter().position(|s| s.id == id)) else { return };
    EMULATORS.with(|e| e.borrow_mut().remove(&id));
    send(json!({"type": "term_close", "id": id}));
    ui.terms.update(|l| {
        l.remove(at);
    });
    if shown(ui) != Some(id) {
        return;
    }
    match ui.terms.with_untracked(|l| l.get(at).or(l.last()).map(|s| s.id)) {
        Some(next) => show(ui, next),
        None => {
            ui.term.set(State::None);
            redraw(ui);
        }
    }
}

/// A terminal's tab shown, the panel revealed (Show Running Tasks).
pub fn show_tab(ui: Ui, id: u64) {
    if ui.terms.with_untracked(|l| l.iter().any(|s| s.id == id)) {
        ui.reveal(Part::Terminal);
        show(ui, id);
    }
}

/// A task's terminal used again, as VS Code does: the new run's tab (`new`) takes the place of the last run's
/// (`old`) when that one has ended, so a task run again has one tab where it had.
pub fn reuse(ui: Ui, send: &Send, old: u64, new: u64) {
    let ended = ui.terms.with_untracked(|l| l.iter().any(|s| s.id == old && s.ended.is_some()));
    if old == new || !ended {
        return;
    }
    EMULATORS.with(|e| e.borrow_mut().remove(&old));
    send(json!({"type": "term_close", "id": old}));
    ui.terms.update(|l| {
        let (Some(at), Some(n)) = (l.iter().position(|s| s.id == old), l.iter().position(|s| s.id == new)) else {
            return;
        };
        let shell = l.remove(n);
        let at = if n < at { at - 1 } else { at };
        l[at] = shell;
    });
    show(ui, new);
}

/// Every terminal let go of, as when another folder is opened: their shells were the side's that is gone, so
/// nothing is sent.
/// One new shell is begun in their place (in the new folder), not given the keys.
pub fn forget_all(ui: Ui, send: &Send) {
    if ui.terms.with_untracked(Vec::is_empty) {
        return;
    }
    EMULATORS.with(|e| e.borrow_mut().clear());
    ui.terms.set(Vec::new());
    ui.term.set(State::None);
    redraw(ui);
    open(ui, send, None);
}

/// VS Code's Terminal: Clear, on the terminal shown.
/// The output that came before it, still kept, is fed first, so that it is cleared too.
pub fn clear(ui: Ui, send: &Send) {
    if let Some(id) = shown(ui) {
        let answers = with(id, |em| {
            let answers = em.feed_kept(usize::MAX);
            em.clear();
            answers
        });
        for a in answers.unwrap_or_default() {
            send(json!({"type": "term_in", "id": id, "data": a}));
        }
        redraw(ui);
    }
}

/// The selection of the terminal shown put on the clipboard; whether there was one.
fn copy(ui: Ui) -> bool {
    let Some(text) = shown(ui).and_then(|id| with(id, |em| em.selected())).flatten() else { return false };
    let _ = floem::Clipboard::set_contents(text);
    true
}

/// Whether the terminal shown has text selected (Copy may run).
fn selected(ui: Ui) -> bool {
    shown(ui).and_then(|id| with(id, |em| em.has_selection())).unwrap_or(false)
}

/// VS Code's Terminal: Select All, on the terminal shown.
pub fn select_all(ui: Ui) {
    if let Some(id) = shown(ui) {
        with(id, Emulator::select_all);
        redraw(ui);
    }
}

pub const COPY_SELECTION: &str = "workbench.action.terminal.copySelection";
pub const PASTE: &str = "workbench.action.terminal.paste";
pub const SELECT_ALL: &str = "workbench.action.terminal.selectAll";

/// VS Code's menu of a right-click in the terminal: New Terminal and Split Terminal; Copy (while text is selected),
/// Paste, Select All; Clear; Kill Terminal. A terminal's tab has its own (`Menu::TerminalTab`): Split Terminal and
/// Kill Terminal. Split Terminal is not there yet, and is drawn dimmed.
fn add_menus() {
    use crate::menus::{Menu, add, item, soon};
    let split = || soon("Split Terminal", "Ctrl+Shift+5");
    add(Menu::TerminalContext, item(crate::workbench::NEW_TERMINAL).title("New Terminal").group("1_create"));
    add(Menu::TerminalContext, split().group("1_create"));
    add(Menu::TerminalContext, item(COPY_SELECTION).title("Copy").group("2_edit"));
    add(Menu::TerminalContext, item(PASTE).title("Paste").group("2_edit"));
    add(Menu::TerminalContext, item(SELECT_ALL).title("Select All").group("2_edit"));
    add(Menu::TerminalContext, item(crate::workbench::CLEAR_TERMINAL).title("Clear").group("3_clear"));
    add(Menu::TerminalContext, item(crate::workbench::KILL_TERMINAL).title("Kill Terminal").group("4_kill"));
    add(Menu::TerminalTab, split().group("1_split"));
    add(Menu::TerminalTab, item(crate::workbench::KILL_TERMINAL).title("Kill Terminal").group("2_kill"));
}

/// The terminal's commands of the clipboard and the selection, as VS Code's. Their keys (Ctrl+Shift+C, Ctrl+Shift+V)
/// are the default table's, the terminal's only (`terminalFocus`).
fn add_commands() {
    use crate::commands::{add, command};
    add(command(COPY_SELECTION, "Terminal", "Copy Selection", |ui, _| {
        copy(ui);
    })
    .enabled(selected));
    add(command(PASTE, "Terminal", "Paste into Active Terminal", paste)
        .enabled(|ui| matches!(ui.term.get_untracked(), State::Running(_))));
    add(command(SELECT_ALL, "Terminal", "Select All", |ui, _| select_all(ui)).enabled(|ui| shown(ui).is_some()));
}

/// A right-click's menu, by the pointer in `view`; the screen (`back`) has the keys again once it closes.
fn open_menu(ui: Ui, send: &Send, view: ViewId, e: &Event, menu: crate::menus::Menu, back: Option<ViewId>) {
    let mut at = crate::widgets::popup::At::pointer(view, e);
    if let Some(back) = back {
        at = at.back(back);
    }
    crate::widgets::popup::open_menu(ui, send, at, menu);
}

/// The clipboard's text typed into the shell (bracketed when the program asks for it).
fn paste(ui: Ui, send: &Send) {
    let State::Running(id) = ui.term.get_untracked() else { return };
    let Ok(text) = floem::Clipboard::get_contents() else { return };
    if text.is_empty() {
        return;
    }
    let mode = with(id, |em| em.mode()).unwrap_or(TermMode::empty());
    let data = if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r")
    };
    typed(ui, id);
    send(json!({"type": "term_in", "id": id, "data": data}));
}

/// Something typed into a terminal: it goes back to the end and its selection clears, as in VS Code, and the
/// caret shows.
fn typed(ui: Ui, id: u64) {
    let blink = ui.state::<Panel>().blink;
    if !blink.get_untracked() {
        blink.set(true);
    }
    if with(id, |em| em.deselect() | em.bottom()) == Some(true) {
        redraw(ui);
    }
}

fn hex(c: u32) -> Color {
    let [_, r, g, b] = c.to_be_bytes();
    Color::rgb8(r, g, b)
}

/// The cell under a place in the screen's view: its row, its column, and the half of the cell pointed at.
fn cell_at(look: &Look, p: floem::kurbo::Point) -> (usize, usize, Side) {
    let x = ((p.x - PAD_X) / cell_width(look)).max(0.0);
    let line = ((p.y - PAD_TOP) / look.line).floor().max(0.0) as usize;
    (line, x as usize, if x.fract() < 0.5 { Side::Left } else { Side::Right })
}

/// The link at a cell of the terminal shown: its first column, the one after its last, where it leads.
fn link_at(ui: Ui, line: usize, column: usize) -> Option<(usize, usize, Link)> {
    let (text, columns) = with(shown(ui)?, |em| em.line_text(line))?;
    let files = ui.state::<crate::citations::Citations>().files.get_untracked();
    let folder = ui.folder.get_untracked();
    let column_of = |byte: usize| columns.get(text[..byte].chars().count()).copied();
    links(&text, &files, &folder).into_iter().find_map(|(range, link)| {
        let from = column_of(range.start)?;
        let to = column_of(range.end).unwrap_or_else(|| columns.last().map_or(0, |c| c + 1));
        (from..to).contains(&column).then_some((from, to, link))
    })
}

/// The screen fitted to the panel's size and the terminal's font: the first terminal starts at it, the others
/// are told it.
fn fit(ui: Ui, send: &Send) {
    let (width, height) = ui.state::<Panel>().rect.get_untracked();
    if width < 1.0 || height < 1.0 {
        return;
    }
    let look = look(ui);
    let columns = ((width - 2.0 * PAD_X - SCROLLBAR) / cell_width(&look)).floor().max(2.0) as usize;
    let lines = ((height - 2.0 * PAD_TOP) / look.line).floor().max(1.0) as usize;
    if ui.term_size.get_untracked() == (columns, lines) {
        return;
    }
    ui.term_size.set((columns, lines));
    // The first terminal starts with the panel's first size; after that every one is fitted to it.
    if ui.term_next.get_untracked() == FIRST_ID && ui.terms.with_untracked(Vec::is_empty) {
        open(ui, send, None);
        return;
    }
    for shell in ui.terms.get_untracked() {
        with(shell.id, |em| em.resize(columns, lines));
        if shell.ended.is_none() {
            send(json!({"type": "term_resize", "id": shell.id, "cols": columns, "rows": lines}));
        }
    }
    redraw(ui);
}

/// What it adds to the window's registries, once at start: the status bar's terminal toggle, and the settings of
/// the terminal followed (each change drawn at once, the screen fitted again to another font).
pub fn register(ui: Ui, send: &Send) {
    add_commands();
    add_menus();
    let panel = ui.state::<Panel>();
    let send = send.clone();
    ui.scope.create_effect(move |before: Option<Look>| {
        let now = panel.look.get();
        if before.is_some() {
            PALETTE.with(|p| *p.borrow_mut() = None);
            EMULATORS.with(|e| e.borrow_mut().values_mut().for_each(|em| em.set_scrollback(now.scrollback)));
            panel.drawn.set(None);
            fit(ui, &send);
            redraw(ui);
        }
        now
    });
    crate::statusbar::add("status.terminal", crate::statusbar::Side::Left, 155, |ui, _send| {
        let t = ui.colors;
        let item = container(icon("terminal", crate::statusbar::ICON))
            .on_click_stop(move |_| ui.toggle_view(Part::Terminal))
            .style(move |s| crate::statusbar::item(t, s).cursor(CursorStyle::Pointer));
        crate::widgets::tip::tooltip(item, || label(|| "Toggle Terminal (Ctrl+`)")).into_any()
    });
}

/// The session's messages of a terminal (what it wrote, that it ended, one it started, the list of them after the
/// window fell behind), taken in. Never taken away (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "term_out" => output(ui, m["id"].as_u64().unwrap_or(0), m["data"].as_str().unwrap_or(""), send),
        "term_exit" => ended(ui, m["id"].as_u64().unwrap_or(0), m["code"].as_i64()),
        "term_started" => started(ui, send, m["id"].as_u64().unwrap_or(0), m["title"].as_str().unwrap_or("")),
        "behind" => {
            ui.state::<Panel>().asked.set(true);
            send(json!({"type": "terms"}));
        }
        // Only the list this window asked for (a page asks for its own when it comes back).
        "terms" if ui.state::<Panel>().asked.get_untracked() => {
            ui.state::<Panel>().asked.set(false);
            reattach(ui, send, m["terms"].as_array().map(Vec::as_slice).unwrap_or(&[]));
        }
        _ => {}
    }
    false
}

/// The panel's view: the screen of the terminal shown and, when there are two or more, the list of them at its
/// right.
pub fn view(ui: Ui, send: Send) -> impl IntoView {
    h_stack((screen_view(ui, send.clone()), tabs(ui, send))).style(|s| s.size_full())
}

/// VS Code's panel title actions for the terminal: New Terminal, Kill Terminal, and the chevron that hides the panel.
pub fn actions(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let new = send.clone();
    h_stack((
        tip(action(t, "add", move || new_terminal(ui, &new)), "New Terminal (Ctrl+Shift+`)"),
        tip(action(t, "trash", move || kill(ui, &send)), "Kill Terminal"),
        tip(action(t, "chevron-down", move || ui.toggle_group_of(Part::Terminal)), "Hide the panel"),
    ))
    .style(|s| s.items_center().gap(4.0))
}

/// VS Code's terminal tabs list: a row for each terminal (the terminal codicon, its name, "(ended)" once it has),
/// the one shown lit, a trash action on the row pointed at; a middle click ends it too.
fn tabs(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    dyn_stack(
        move || ui.terms.get(),
        |s: &Shell| (s.id, s.title()),
        move |shell: Shell| {
            let id = shell.id;
            let name = shell.title();
            let over = create_rw_signal(false);
            let lit = move || matches!(ui.term.get(), State::Running(n) | State::Ended(n, _) if n == id);
            let (send, middle, menu) = (send.clone(), send.clone(), send.clone());
            let trash = container(icon("trash", 16.0)).on_click_stop(move |_| close(ui, &send, id)).style(move |s| {
                let c = t.get();
                s.width(crate::widgets::look::H_SM)
                    .height(crate::widgets::look::H_SM)
                    .flex_shrink(0.0_f32)
                    .items_center()
                    .justify_center()
                    .border_radius(crate::widgets::look::R_MD)
                    .color(c.icon)
                    .hover(|s| s.background(c.toolbar_hover))
                    // On the row pointed at and on the one shown, as an editor tab's close button.
                    .apply_if(!over.get() && !lit(), |s| s.hide())
            });
            let text = label(move || name.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_ellipsis().selectable(false));
            let row = h_stack((icon("terminal", 16.0), text, trash));
            let row_id = row.id();
            row.on_click_stop(move |_| show(ui, id))
                // A right-click shows the terminal, then its tab's menu (about the terminal shown).
                .on_secondary_click_stop(move |e| {
                    show(ui, id);
                    open_menu(ui, &menu, row_id, e, crate::menus::Menu::TerminalTab, None);
                })
                .on_event(EventListener::PointerDown, move |e| match e {
                    Event::PointerDown(p) if p.button.is_auxiliary() => {
                        close(ui, &middle, id);
                        EventPropagation::Stop
                    }
                    _ => EventPropagation::Continue,
                })
                .on_event_cont(EventListener::PointerEnter, move |_| over.set(true))
                .on_event_cont(EventListener::PointerLeave, move |_| over.set(false))
                .style(move |s| {
                    let c = t.get();
                    let lit = lit();
                    s.height(TAB)
                        .width_full()
                        .items_center()
                        .gap(6.0)
                        .padding_left(10.0)
                        .padding_right(4.0)
                        .font_size(13.0)
                        .color(c.fg)
                        .cursor(CursorStyle::Pointer)
                        .apply_if(lit, |s| s.background(c.list_inactive))
                        .apply_if(!lit, |s| s.hover(|s| s.background(c.list_hover)))
                })
        },
    )
    .style(move |s| {
        let c = t.get();
        s.flex_col()
            .width(TABS)
            .height_full()
            .flex_shrink(0.0_f32)
            .border_left(1.0)
            .border_color(c.panel_border)
            .background(c.terminal_bg)
            .apply_if(ui.terms.with(|l| l.len() < 2), |s| s.hide())
    })
}

/// The caret blinking while the screen has the keys (and `cursorBlinking` is on): shown, then hidden, each
/// [`BLINK_MS`], until another round begins (`round` counts them, so an old one stops).
fn blink_on(blink: RwSignal<bool>, round: Rc<Cell<u64>>, mine: u64) {
    floem::action::exec_after(std::time::Duration::from_millis(BLINK_MS), move |_| {
        if round.get() == mine {
            blink.update(|b| *b = !*b);
            blink_on(blink, round, mine);
        }
    });
}

/// The screen's scrollbar, as VS Code's: a slider at the right as tall as the screen is of what is kept, where the
/// screen is in it; dragged, it scrolls.
fn scrollbar(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let panel = ui.state::<Panel>();
    // Where a drag began: the pointer's height and how far back the screen was.
    let from = create_rw_signal(None::<(f64, usize)>);
    let geometry = move || {
        let height = panel.rect.get().1;
        let (lines, history, offset) =
            ui.term_screen.with(|s| (s.rows.len().max(1) as f64, s.history as f64, s.offset as f64));
        let thumb = (height * lines / (lines + history)).max(20.0).min(height);
        let top = if history > 0.0 { (height - thumb) * (history - offset) / history } else { 0.0 };
        (height, thumb, top, history)
    };
    let bar = empty();
    let bar_id = bar.id();
    bar.on_event(EventListener::PointerDown, move |e| {
        let Event::PointerDown(p) = e else { return EventPropagation::Continue };
        let offset = ui.term_screen.with_untracked(|s| s.offset);
        from.set(Some((p.pos.y, offset)));
        bar_id.request_active();
        EventPropagation::Stop
    })
    .on_event(EventListener::PointerMove, move |e| {
        let (Event::PointerMove(p), Some((y, offset))) = (e, from.get_untracked()) else {
            return EventPropagation::Continue;
        };
        let (height, thumb, _, history) = geometry();
        let per_px = history / (height - thumb).max(1.0);
        let to = (offset as f64 - (p.pos.y - y) * per_px).round().clamp(0.0, history) as usize;
        if let Some(id) = shown(ui) {
            with(id, |em| em.scroll_to(to));
            redraw(ui);
        }
        EventPropagation::Stop
    })
    .on_event_cont(EventListener::PointerUp, move |_| from.set(None))
    .style(move |s| {
        let c = t.get();
        let (_, thumb, top, history) = geometry();
        s.absolute()
            .inset_right(crate::workbench::SCROLLBAR_INSET)
            .inset_top(top)
            .width(crate::workbench::SCROLLBAR)
            .height(thumb)
            .border_radius(crate::widgets::look::R_SM)
            .background(if from.get().is_some() { c.scrollbar_hover } else { c.scrollbar })
            .hover(|s| s.background(c.scrollbar_hover))
            .apply_if(history == 0.0, |s| s.hide())
    })
}

/// The text of each run of a row, shaped: kept while some row shows those runs (output that scrolls moves the rows'
/// shapes up, it shapes only the new rows), let go once none does. `shaped` counts the rows shaped, for the tests.
/// What a row is shaped into is `T` (a test counts, the window shapes text).
struct Shapes<T = Vec<TextLayout>> {
    /// The font they were shaped in (its family, size and line); another shapes every row again.
    font: Option<(String, f64, f64)>,
    rows: HashMap<Vec<Run>, Rc<T>>,
    shaped: usize,
}

impl<T> Default for Shapes<T> {
    fn default() -> Self {
        Shapes { font: None, rows: HashMap::new(), shaped: 0 }
    }
}

impl<T> Shapes<T> {
    /// The shapes of a screen's rows, each row shaped by `make` when no row had its runs at the last screen.
    fn of(&mut self, screen: &Screen, look: &Look, mut make: impl FnMut(&[Run]) -> T) -> Vec<Rc<T>> {
        let font = (look.family.clone(), look.size, look.line);
        if self.font.as_ref() != Some(&font) {
            self.rows.clear();
            self.font = Some(font);
        }
        let mut kept: HashMap<Vec<Run>, Rc<T>> = HashMap::with_capacity(screen.rows.len());
        let shapes = screen
            .rows
            .iter()
            .map(|runs| {
                if let Some(s) = kept.get(runs) {
                    return s.clone();
                }
                let s = self.rows.remove(runs).unwrap_or_else(|| {
                    self.shaped += 1;
                    Rc::new(make(runs))
                });
                kept.insert(runs.clone(), s.clone());
                s
            })
            .collect();
        self.rows = kept;
        shapes
    }
}

/// The terminal's font, as text is shaped in it.
fn font_attrs<'a>(look: &Look, family: &'a [FamilyOwned]) -> Attrs<'a> {
    Attrs::new().family(family).font_size(look.size as f32).line_height(LineHeightValue::Px(look.line as f32))
}

/// A run's text shaped in the terminal's font, in a colour.
fn shape(text: &str, attrs: Attrs, run: &Run, colour: Color) -> TextLayout {
    let mut attrs = attrs.color(colour);
    if run.bold {
        attrs = attrs.weight(floem::text::Weight::BOLD);
    }
    if run.italic && *crate::widgets::ITALIC {
        attrs = attrs.style(floem::text::Style::Italic);
    }
    let mut l = TextLayout::new();
    l.set_text(text, AttrsList::new(attrs));
    l
}

/// The screen's rows, painted in one view from their kept shapes: the runs' backgrounds and the selection under
/// the text, underlines, and the caret over it (a caret that blinks shapes nothing; one that moves, its rows).
struct Grid {
    id: ViewId,
    ui: Ui,
    focused: RwSignal<bool>,
    shapes: Shapes,
}

fn grid(ui: Ui, focused: RwSignal<bool>) -> impl IntoView {
    let view = Grid { id: ViewId::new(), ui, focused, shapes: Shapes::default() };
    let id = view.id;
    let panel = ui.state::<Panel>();
    create_effect(move |_| {
        ui.term_screen.track();
        panel.look.track();
        ui.colors.track();
        focused.track();
        panel.blink.track();
        id.request_paint();
    });
    view.style(|s| s.width_full().flex_grow(1.0_f32).min_height(0.0))
}

impl View for Grid {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let Some(size) = self.id.get_size() else { return };
        let (ui, panel) = (self.ui, self.ui.state::<Panel>());
        let c = ui.colors.get_untracked();
        let look = panel.look.get_untracked();
        let (w, h) = (cell_width(&look), look.line);
        let shapes = &mut self.shapes;
        let family: Vec<FamilyOwned> = FamilyOwned::parse_list(&look.family).collect();
        let attrs = font_attrs(&look, &family);
        cx.save();
        cx.clip(&Rect::new(0.0, 0.0, size.width, size.height));
        ui.term_screen.with_untracked(|s| {
            let rows = shapes.of(s, &look, |runs| runs.iter().map(|r| shape(&r.text, attrs, r, hex(r.fg))).collect());
            for (i, (runs, shaped)) in s.rows.iter().zip(&rows).enumerate() {
                let y = i as f64 * h;
                if y >= size.height {
                    break;
                }
                for run in runs {
                    let x = run.column as f64 * w;
                    let bg = if run.selected { Some(c.terminal_selection) } else { run.bg.map(hex) };
                    if let Some(bg) = bg {
                        cx.fill(&Rect::new(x, y, x + run.cells as f64 * w, y + h), bg, 0.0);
                    }
                }
                for (run, text) in runs.iter().zip(shaped.iter()) {
                    let x = run.column as f64 * w;
                    cx.draw_text(text, floem::kurbo::Point::new(x, y));
                    if run.underline {
                        cx.fill(&Rect::new(x, y + h - 1.0, x + run.cells as f64 * w, y + h), hex(run.fg), 0.0);
                    }
                }
            }
            // The caret: an outline while the screen has not the keys, else its shape (gone while blinked off).
            let Some((line, column)) = s.cursor else { return };
            let under = s.rows.get(line).and_then(|r| r.iter().find(|r| r.column == column));
            let (x, y) = (column as f64 * w, line as f64 * h);
            let cell = Rect::new(x, y, x + under.map_or(1, |r| r.cells.max(1)) as f64 * w, y + h);
            if !self.focused.get_untracked() {
                cx.stroke(&cell.inset(-0.5), c.cursor, &floem::kurbo::Stroke::new(1.0));
                return;
            }
            let (caret, blinks) = (look.caret, look.blink);
            if blinks && !panel.blink.get_untracked() {
                return;
            }
            match caret {
                Caret::Block => {
                    cx.fill(&cell, c.cursor, 0.0);
                    if let Some(run) = under {
                        cx.draw_text(&shape(&run.text, attrs, run, c.terminal_bg), floem::kurbo::Point::new(x, y));
                    }
                }
                Caret::Line => cx.fill(&Rect::new(x, y, x + 2.0, y + h), c.cursor, 0.0),
                Caret::Underline => cx.fill(&Rect::new(x, y + h - 2.0, cell.x1, y + h), c.cursor, 0.0),
            }
        });
        cx.restore();
    }
}

/// The screen of the terminal shown: its rows, the keys it takes, the mouse's selection, its links, its scrollbar.
fn screen_view(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let panel = ui.state::<Panel>();
    let focused = create_rw_signal(false);
    // The cell a drag has reached (none: no button is held).
    let drag = create_rw_signal(None::<(usize, usize, Side)>);
    let on_resize = {
        let send = send.clone();
        move |r: floem::kurbo::Rect| {
            let size = (r.width(), r.height());
            if panel.rect.get_untracked() != size {
                panel.rect.set(size);
            }
            fit(ui, &send);
        }
    };
    let rows = grid(ui, focused);
    // The rows the output of an ended terminal takes (none while it runs).
    let ended_at = floem::reactive::create_memo(move |_| {
        matches!(ui.term.get(), State::Ended(..)).then(|| ui.term_screen.with(used_rows))
    });
    let ended_line = label(move || match ui.term.get() {
        State::Ended(id, code) if id >= FIRST_DRIVER_TERM => task_ended_text(code),
        State::Ended(_, code) => ended_text(code),
        _ => String::new(),
    })
    // Under the output, as VS Code writes it; at the panel's foot over the screen's last rows when the output
    // reaches there, wrapped (the rows fill the panel, so a line after them would be cut off below it).
    .style(move |s| {
        let c = t.get();
        let line = panel.look.with(|l| l.line);
        let top = ended_at
            .get()
            .map(|rows| PAD_TOP + rows as f64 * line)
            .filter(|top| top + 3.0 * line <= panel.rect.get().1);
        let s = s.absolute().inset_left(0.0).inset_right(0.0);
        match top {
            Some(top) => s.inset_top(top),
            None => s.inset_bottom(0.0),
        }
        .padding_horiz(PAD_X)
        .padding_vert(4.0)
        .text_overflow(floem::style::TextOverflow::Wrap)
        .background(c.terminal_bg)
        .color(c.desc)
        .apply_if(!matches!(ui.term.get(), State::Ended(..)), |s| s.hide())
    });
    // The link under the pointer, underlined.
    let underline = empty().style(move |s| {
        let look = panel.look.get();
        match panel.hover.get() {
            Some((line, from, to)) => {
                let w = cell_width(&look);
                s.absolute()
                    .inset_left(PAD_X + from as f64 * w)
                    .inset_top(PAD_TOP + (line + 1) as f64 * look.line - 1.0)
                    .width((to - from) as f64 * w)
                    .height(1.0)
                    .background(t.get().terminal_fg)
            }
            None => s.hide(),
        }
    });
    let body = v_stack((rows, ended_line, underline, scrollbar(ui)));
    let id = body.id();
    // The keys given to the terminal when one is made or chosen (not when the view is first drawn).
    create_effect(move |drawn: Option<()>| {
        ui.term_focus.get();
        if drawn.is_some() {
            id.request_focus();
        }
    });
    // The caret blinks while the screen has the keys and the setting has it blink.
    let round = Rc::new(Cell::new(0_u64));
    create_effect(move |_| {
        let on = focused.get() && panel.look.with(|l| l.blink);
        round.set(round.get() + 1);
        if !panel.blink.get_untracked() {
            panel.blink.set(true);
        }
        if on {
            blink_on(panel.blink, round.clone(), round.get());
        }
    });
    let (keys, mouse, menu) = (send.clone(), send.clone(), send);
    crate::keymap::tracked(body.keyboard_navigable(), crate::keymap::Focus::Terminal)
        .on_event_cont(EventListener::FocusGained, move |_| focused.set(true))
        .on_event_cont(EventListener::FocusLost, move |_| focused.set(false))
        .on_resize(on_resize)
        .on_secondary_click_stop(move |e| {
            if matches!(right_click(ui).as_str(), "default" | "selectWord") {
                open_menu(ui, &menu, id, e, crate::menus::Menu::TerminalContext, Some(id));
            }
        })
        .on_event(EventListener::PointerDown, move |e| {
            let Event::PointerDown(p) = e else { return EventPropagation::Continue };
            id.request_focus();
            let Some(shell) = shown(ui) else { return EventPropagation::Stop };
            // A right-click shows the terminal's menu when it is let go, the selection kept, as VS Code's
            // `terminal.integrated.rightClickBehavior` has it; it can copy and paste instead, as Windows' does.
            if p.button.is_secondary() {
                match right_click(ui).as_str() {
                    "copyPaste" => {
                        if copy(ui) {
                            with(shell, |em| em.deselect());
                            redraw(ui);
                        } else {
                            paste(ui, &mouse);
                        }
                    }
                    "paste" => paste(ui, &mouse),
                    "nothing" => {}
                    word => {
                        if word == "selectWord" {
                            let (line, column, side) = cell_at(&look(ui), p.pos);
                            with(shell, |em| em.select(SelectionType::Semantic, line, column, side));
                            redraw(ui);
                        }
                        return EventPropagation::Continue;
                    }
                }
                return EventPropagation::Stop;
            }
            if !p.button.is_primary() {
                return EventPropagation::Continue;
            }
            let look = look(ui);
            let (line, column, side) = cell_at(&look, p.pos);
            // Ctrl+click follows a link, as in VS Code: a file of the project opens at its line, an address in
            // the browser.
            if p.modifiers.contains(Modifiers::CONTROL)
                && let Some((_, _, link)) = link_at(ui, line, column)
            {
                crate::citations::open(ui, &link);
                return EventPropagation::Stop;
            }
            // A press begins a selection of cells, a second one of the word there, a third of the line; the
            // moves that follow, wherever the pointer goes, take it further.
            let kind = match p.count {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            with(shell, |em| em.select(kind, line, column, side));
            drag.set(Some((line, column, side)));
            id.request_active();
            redraw(ui);
            EventPropagation::Stop
        })
        .on_event_cont(EventListener::PointerMove, move |e| {
            let Event::PointerMove(p) = e else { return };
            let Some(shell) = shown(ui) else { return };
            let at = cell_at(&look(ui), p.pos);
            let Some(last) = drag.get_untracked() else {
                // No button held: the link under the pointer is underlined.
                let over = link_at(ui, at.0, at.1).map(|(from, to, _)| (at.0, from, to));
                if panel.hover.get_untracked() != over {
                    panel.hover.set(over);
                }
                return;
            };
            if at != last {
                drag.set(Some(at));
                with(shell, |em| em.drag(at.0, at.1, at.2));
                redraw(ui);
            }
        })
        .on_event_cont(EventListener::PointerLeave, move |_| {
            if panel.hover.get_untracked().is_some() {
                panel.hover.set(None);
            }
        })
        .on_event_cont(EventListener::PointerUp, move |_| drag.set(None))
        .on_event(EventListener::PointerWheel, move |e| {
            if let (Event::PointerWheel(w), Some(shell)) = (e, shown(ui)) {
                let lines = (-w.delta.y / look(ui).line).round() as i32;
                with(shell, |em| em.scroll(if lines == 0 { -w.delta.y.signum() as i32 } else { lines }));
                if panel.hover.get_untracked().is_some() {
                    panel.hover.set(None);
                }
                redraw(ui);
            }
            EventPropagation::Stop
        })
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            crate::widgets::tip::hide();
            let m = k.modifiers;
            let ctrl = m.contains(Modifiers::CONTROL);
            let letter = |l: &str| matches!(&k.key.logical_key, Key::Character(c) if c.eq_ignore_ascii_case(l));
            // The workbench's own keys stay the workbench's, as VS Code skips them in the shell (`keys_hook.rs`).
            if crate::keys_hook::terminal(ui, &k.key.logical_key, m) {
                return EventPropagation::Continue;
            }
            // Ctrl+Shift+C copies the selection, as in VS Code's terminal.
            if ctrl && m.contains(Modifiers::SHIFT) && letter("c") {
                copy(ui);
                return EventPropagation::Stop;
            }
            let held = matches!(
                &k.key.logical_key,
                Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super | NamedKey::Meta)
            );
            let id = match ui.term.get_untracked() {
                State::Running(id) => id,
                _ if held => return EventPropagation::Continue,
                // Any key starts another shell in the place of one that ended, or when every one was killed.
                // A task's (the session's own) is closed: its next run opens one of its own.
                State::Ended(old, _) if old >= FIRST_DRIVER_TERM => {
                    close(ui, &keys, old);
                    return EventPropagation::Stop;
                }
                State::Ended(old, _) => {
                    open(ui, &keys, Some(old));
                    return EventPropagation::Stop;
                }
                State::None => {
                    open(ui, &keys, None);
                    return EventPropagation::Stop;
                }
            };
            // Ctrl+Shift+V pastes, as in VS Code's terminal.
            if ctrl && m.contains(Modifiers::SHIFT) && letter("v") {
                paste(ui, &keys);
                return EventPropagation::Stop;
            }
            let mode = with(id, |em| em.mode()).unwrap_or(TermMode::empty());
            match key_bytes(&k.key.logical_key, k.key.text.as_deref(), m, mode) {
                Some(data) => {
                    typed(ui, id);
                    keys(json!({"type": "term_in", "id": id, "data": data}));
                    EventPropagation::Stop
                }
                None => EventPropagation::Continue,
            }
        })
        .style(move |s| {
            let c = t.get();
            let look = panel.look.get();
            s.flex_grow(1.0_f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .height_full()
                .padding_left(PAD_X)
                .padding_right(PAD_X + SCROLLBAR)
                .padding_top(PAD_TOP)
                .font_family(look.family)
                .font_size(look.size as f32)
                .background(c.terminal_bg)
                .color(c.terminal_fg)
                .cursor(if panel.hover.get().is_some() { CursorStyle::Pointer } else { CursorStyle::Text })
        })
}

/// The theme changed: the screen drawn again in its colours.
pub fn recolour(ui: Ui) {
    PALETTE.with(|p| *p.borrow_mut() = None);
    ui.state::<Panel>().drawn.set(None);
    redraw(ui);
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use floem::reactive::SignalGet;

    fn first(ui: Ui) -> String {
        ui.term_screen
            .get_untracked()
            .rows
            .first()
            .map(|r| r.iter().map(|x| x.text.as_str()).collect::<String>().trim_end().to_string())
            .unwrap_or_default()
    }

    /// The next turn of the window's loop: the output kept fed, as the timer `output` arms would (it does not run
    /// in a test).
    fn frame(ui: Ui, send: &Send) {
        if ui.state::<Panel>().due.get_untracked() {
            flush(ui, send);
        }
    }

    /// `yes | head -n 1000000`: 3 MB of output in the pieces the shell's reads give (4 KB), all come at once. None
    /// is fed as it comes; each turn of the window's loop feeds a slice of it (at most `MOST`, for `BUDGET`) and
    /// reads the screen out once, so the window answers a key between turns. Then a key's echo at a prompt reads
    /// only the caret's row. Printed (`--nocapture`): the turns and the longest; held: the work, not the clock.
    #[test]
    fn a_flood_of_output_is_fed_a_slice_a_turn_and_an_echo_reads_one_row() {
        let ui = Ui::new();
        let sent = Rc::new(Cell::new(0_usize));
        // What the window told the driver it drew, a turn at a time: (the terminal, the bytes).
        let acks = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let (sent, acks) = (sent.clone(), acks.clone());
            Rc::new(move |m| match m["type"].as_str() {
                Some("term_ack") => acks.borrow_mut().push((m["id"].as_u64(), m["bytes"].as_u64().unwrap_or(0))),
                _ => sent.set(sent.get() + 1),
            })
        };
        new_terminal(ui, &send);
        let id = FIRST_ID;
        let panel = ui.state::<Panel>();
        let sets = Rc::new(Cell::new(0_usize));
        {
            let sets = sets.clone();
            create_effect(move |_| {
                ui.term_screen.track();
                sets.set(sets.get() + 1);
            });
        }
        let (redraws, set) = (panel.redraws.get_untracked(), sets.get());
        let flood = "y\r\n".repeat(1_000_000);
        let pieces: Vec<&str> =
            flood.as_bytes().chunks(4096).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
        for piece in &pieces {
            output(ui, id, piece, &send);
        }
        assert_eq!(panel.redraws.get_untracked(), redraws, "nothing is read out as it comes");
        assert_eq!(with(id, |em| em.kept()), Some(flood.len()), "nothing is fed as it comes");
        let (mut turns, mut longest, from) = (0, std::time::Duration::ZERO, std::time::Instant::now());
        while panel.due.get_untracked() {
            let at = std::time::Instant::now();
            frame(ui, &send);
            longest = longest.max(at.elapsed());
            turns += 1;
            let fed = panel.fed.get_untracked();
            assert!(fed > 0 && fed <= MOST, "turn {turns} fed {fed} bytes");
            assert_eq!(panel.redraws.get_untracked() - redraws, turns, "the screen is read out once a turn");
        }
        println!(
            "{} pieces ({} bytes): {turns} turns, the longest {longest:?}, all {:?}",
            pieces.len(),
            flood.len(),
            from.elapsed()
        );
        assert!(turns >= flood.len().div_ceil(MOST), "{turns} turns");
        assert!(sets.get() - set <= turns);
        assert_eq!(with(id, |em| em.kept()), Some(0));
        assert_eq!(first(ui), "y");
        frame(ui, &send);
        assert_eq!(panel.redraws.get_untracked() - redraws, turns, "a turn with no output reads nothing");
        assert_eq!(sent.get(), 1, "only the terminal's opening was sent: `yes` asks nothing");
        // The driver was told of every byte drawn, once a turn, so it read on (and waits while much is ahead).
        let acks = acks.take();
        assert_eq!(acks.len(), turns, "one acknowledgement a turn");
        assert!(acks.iter().all(|(of, bytes)| *of == Some(id) && *bytes > 0));
        assert_eq!(acks.iter().map(|(_, b)| *b as usize).sum::<usize>(), flood.len());
        // At a prompt, a key's echo changes one row: only it is read out again.
        output(ui, id, "$ ", &send);
        frame(ui, &send);
        let read = with(id, |em| em.rows_read.get()).unwrap_or_default();
        output(ui, id, "l", &send);
        frame(ui, &send);
        let rows = ui.term_screen.with_untracked(|s| s.rows.len());
        assert_eq!(with(id, |em| em.rows_read.get()).unwrap_or_default() - read, 1, "of {rows} rows");
        let caret_row = ui.term_screen.with_untracked(|s| s.cursor.map_or(0, |c| c.0));
        let row_text =
            ui.term_screen.with_untracked(|s| s.rows[caret_row].iter().map(|r| r.text.clone()).collect::<String>());
        assert_eq!(row_text.trim_end(), "$ l");
    }

    /// Output that scrolls moves every row up a line: the rows' shapes are kept and moved with them, and only the
    /// row the new line is on (and the caret's, below it) is shaped. A view a row (the screen as it was drawn)
    /// built every row again, its key being the row's place and its runs.
    #[test]
    fn output_that_scrolls_shapes_only_its_new_rows() {
        let p = Palette::of(&json!({}), true);
        let look = Look::of("", 14.0, 1.0, "block", true, 1000.0, 1.0);
        let mut e = Emulator::new(40, 20);
        for i in 0..40 {
            e.feed(&format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 7));
        }
        let mut shapes: Shapes<usize> = Shapes::default();
        let before = e.screen(&p);
        shapes.of(&before, &look, |runs| runs.len());
        let first = shapes.shaped;
        assert!(first <= before.rows.len(), "{first} rows shaped for {}", before.rows.len());
        e.feed("line 40\r\n");
        let after = e.screen(&p);
        shapes.of(&after, &look, |runs| runs.len());
        // The rows a view a row would have built again: every one whose place or runs changed.
        let rebuilt = (0..after.rows.len()).filter(|i| before.rows.get(*i) != after.rows.get(*i)).count();
        println!("a line of output scrolled: {} rows shaped, {rebuilt} a view a row rebuilt", shapes.shaped - first);
        assert!(shapes.shaped - first <= 2, "{} rows shaped", shapes.shaped - first);
        assert!(rebuilt >= 18, "{rebuilt}");
        // Shapes of rows no longer shown are let go.
        assert!(shapes.rows.len() <= after.rows.len());
    }

    /// A right-click in the terminal shows VS Code's menu (not the clipboard pasted into the shell): Copy only
    /// while text is selected, Select All selecting every line; a tab's right-click its own menu.
    #[test]
    fn a_right_click_shows_vs_codes_terminal_menu() {
        use crate::menus::{Menu, Row, rows};
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        crate::workbench::register(ui, &send);
        register(ui, &send);
        new_terminal(ui, &send);
        let titles = |menu| -> Vec<String> {
            rows(ui, menu)
                .iter()
                .map(|r| match r {
                    Row::Line => "-".to_string(),
                    Row::Entry { title, command, .. } => {
                        format!("{title}{}", if command.is_some() { "" } else { " (dimmed)" })
                    }
                })
                .collect()
        };
        let menu = [
            "New Terminal",
            "Split Terminal (dimmed)",
            "-",
            "Copy (dimmed)",
            "Paste",
            "Select All",
            "-",
            "Clear",
            "-",
            "Kill Terminal",
        ];
        assert_eq!(titles(Menu::TerminalContext), menu);
        output(ui, FIRST_ID, "one\r\ntwo\r\n$ ", &send);
        frame(ui, &send);
        assert!(crate::commands::run(ui, &send, SELECT_ALL));
        let all = with(FIRST_ID, |em| em.selected()).flatten().unwrap_or_default();
        assert!(all.starts_with("one\ntwo\n$"), "{all:?}");
        assert_eq!(titles(Menu::TerminalContext)[3], "Copy");
        assert!(ui.term_screen.with_untracked(|s| s.rows[0].iter().all(|r| r.selected)));
        assert_eq!(titles(Menu::TerminalTab), ["Split Terminal (dimmed)", "-", "Kill Terminal"]);
    }

    #[test]
    fn a_window_keeps_several_terminals_and_shows_one() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            Rc::new(move |v: serde_json::Value| sent.borrow_mut().push(v))
        };
        let of = |kind: &str| -> Vec<u64> {
            sent.borrow().iter().filter(|v| v["type"] == kind).filter_map(|v| v["id"].as_u64()).collect()
        };
        new_terminal(ui, &send);
        new_terminal(ui, &send);
        let (a, b) = (FIRST_ID, FIRST_ID + 1);
        assert_eq!(of("term_open"), [a, b]);
        assert_eq!(sent.borrow()[0]["cols"], 80);
        assert_eq!(ui.term.get_untracked(), State::Running(b));
        assert_eq!(ui.term_focus.get_untracked(), 2);
        // Each has its own screen; the output of the one not shown is kept for when it is.
        output(ui, a, "first", &send);
        frame(ui, &send);
        assert_eq!(first(ui), "");
        output(ui, b, "second", &send);
        frame(ui, &send);
        assert_eq!(first(ui), "second");
        show(ui, a);
        assert_eq!((ui.term.get_untracked(), first(ui)), (State::Running(a), "first".to_string()));
        // One that ends while another is shown says so once it is shown; a key's new shell takes its place.
        ended(ui, b, Some(3));
        assert_eq!(ui.term.get_untracked(), State::Running(a));
        show(ui, b);
        assert_eq!(ui.term.get_untracked(), State::Ended(b, Some(3)));
        open(ui, &send, Some(b));
        let c = FIRST_ID + 2;
        assert_eq!(ui.terms.get_untracked().iter().map(|s| s.id).collect::<Vec<_>>(), [a, c]);
        assert_eq!(ui.term.get_untracked(), State::Running(c));
        // Clear is the shown one's, and what was typed stays the first line.
        output(ui, c, "one\r\ntwo\r\n$ ", &send);
        frame(ui, &send);
        clear(ui, &send);
        assert_eq!(first(ui), "$");
        // Killed: closed in the session, its late output not taken, the one beside it shown.
        kill(ui, &send);
        assert_eq!(of("term_close"), [b, c]);
        output(ui, c, "late", &send);
        frame(ui, &send);
        assert_eq!((ui.term.get_untracked(), first(ui)), (State::Running(a), "first".to_string()));
        kill(ui, &send);
        assert_eq!(ui.term.get_untracked(), State::None);
        assert!(ui.terms.get_untracked().is_empty());
        assert_eq!(ui.term_screen.get_untracked(), Screen::default());
        // Another after every one was killed takes a number none had.
        new_terminal(ui, &send);
        assert_eq!(ui.term.get_untracked(), State::Running(FIRST_ID + 3));
    }

    #[test]
    fn tabs_say_their_names_and_when_they_ended_and_the_sessions_own_show_at_once() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            Rc::new(move |v: serde_json::Value| sent.borrow_mut().push(v))
        };
        new_terminal(ui, &send);
        let a = FIRST_ID;
        let titles = || ui.terms.get_untracked().iter().map(Shell::title).collect::<Vec<_>>();
        assert_eq!(titles(), ["bash 1"]);
        ended(ui, a, Some(2));
        assert_eq!(titles(), ["bash 1 (ended)"]);
        assert_eq!(ended_text(Some(2)), "The shell ended with exit code 2. Press any key to start a new one.");
        // A terminal the session started (a task) is listed and shown, and fitted to the panel.
        let task = FIRST_DRIVER_TERM + 4;
        take(ui, &json!({"type": "term_started", "id": task, "title": "Task - build", "kind": "task"}), &send);
        assert_eq!(titles(), ["bash 1 (ended)", "Task - build"]);
        assert_eq!(ui.term.get_untracked(), State::Running(task));
        assert!(sent.borrow().iter().any(|v| v["type"] == "term_resize" && v["id"] == task));
        output(ui, task, "building", &send);
        frame(ui, &send);
        assert_eq!(first(ui), "building");
        // Behind the session's messages: the window asks for its terminals and draws them again from what they
        // last showed; one the list does not have ended meanwhile. A list it did not ask for is the page's.
        take(ui, &json!({"type": "terms", "terms": []}), &send);
        assert_eq!(ui.term.get_untracked(), State::Running(task));
        take(ui, &json!({"type": "behind"}), &send);
        assert!(sent.borrow().iter().any(|v| v["type"] == "terms"));
        let n = sent.borrow().len();
        let screen = "built\r\n\x1b[6n";
        take(ui, &json!({"type": "terms", "terms": [{"id": task, "screen": screen, "title": "Task - build"}]}), &send);
        assert_eq!(first(ui), "built");
        // What the old screen asked is not answered again into the shell.
        assert!(sent.borrow()[n..].iter().all(|v| v["type"] != "term_in"));
        new_terminal(ui, &send);
        let b = FIRST_ID + 1;
        take(ui, &json!({"type": "behind"}), &send);
        take(ui, &json!({"type": "terms", "terms": [{"id": task, "screen": ""}]}), &send);
        assert_eq!(ui.term.get_untracked(), State::Ended(b, None));
    }

    #[test]
    fn a_chat_blocks_run_opens_a_terminal_in_the_folder_and_types_its_lines() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            Rc::new(move |v: serde_json::Value| sent.borrow_mut().push(v))
        };
        run_text(ui, &send, "cd web\r\nnpm test\n\n");
        let s = sent.borrow();
        assert_eq!(s.len(), 2, "{s:?}");
        assert_eq!(s[0]["type"], "term_open");
        assert!(s[0].get("cwd").is_none(), "the working folder: the session's own");
        assert_eq!(s[1], json!({"type": "term_in", "id": s[0]["id"], "data": "cd web\rnpm test\r"}));
        assert_eq!(ui.term.get_untracked(), State::Running(s[0]["id"].as_u64().expect("id")));
    }

    /// What Run types is the block's text alone: no control byte (an escape, a bell, a delete, C1's) reaches the
    /// shell, tabs stay, and every line break is one Enter. It is typed into a new terminal, never one that runs
    /// something already.
    #[test]
    fn a_chat_blocks_run_types_no_control_bytes_and_never_into_a_running_terminal() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let sent = sent.clone();
            Rc::new(move |v: serde_json::Value| sent.borrow_mut().push(v))
        };
        new_terminal(ui, &send);
        let running = ui.term.get_untracked();
        run_text(ui, &send, "ls\x1b[31m\x07\r\n\techo\x7f hi\u{9b}x\rnext\x03\n\x04");
        let s = sent.borrow();
        let typed = s.iter().find(|m| m["type"] == "term_in").expect("typed");
        assert_eq!(typed["data"], "ls[31m\r\techo hix\rnext\r");
        assert_ne!(State::Running(typed["id"].as_u64().expect("id")), running, "a new terminal");
    }

    #[test]
    fn the_terminals_look_is_read_from_its_settings() {
        let l = Look::of("", 14.0, 1.0, "underline", false, 500.0, 4.5);
        assert_eq!((l.family.as_str(), l.size, l.line), (MONO_FONT.as_str(), 14.0, 17.0));
        assert_eq!((l.caret, l.blink, l.scrollback, l.contrast), (Caret::Underline, false, 500, 4.5));
        let l = Look::of(" Fira Code ", 0.0, 1.5, "bogus", true, -1.0, 40.0);
        assert_eq!((l.family.as_str(), l.size, l.line, l.caret), ("Fira Code", 14.0, 25.0, Caret::Block));
        assert_eq!((l.scrollback, l.contrast), (0, 21.0));
        // The window's own, before the session says anything: the schema's defaults.
        let ui = Ui::new();
        let now = look(ui);
        assert_eq!((now.size, now.line, now.scrollback, now.blink), (13.0, 16.0, 10_000, true));
    }
}
