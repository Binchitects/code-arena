//! Syntax colours as VS Code's: the file's grammar (TextMate's, as VS Code's are, through syntect) gives each run of
//! text its scopes, and the theme's `tokenColors` colour them by the very same rules. The parse is kept a line at a
//! time, so an edit parses again from its line only.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::str::FromStr;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use floem::peniko::Color;
use floem::text::{Attrs, AttrsList, FamilyOwned, Stretch, Style as FontSlant, Weight};
use floem::views::editor::EditorStyle;
use floem::views::editor::core::buffer::rope_text::{RopeText, RopeTextVal};
use floem::views::editor::core::xi_rope::compare::RopeScanner;
use floem::views::editor::core::xi_rope::{Rope, RopeDelta};
use floem::views::editor::id::EditorId;
use floem::views::editor::layout::{LineExtraStyle, TextLayoutLine};
use floem::views::editor::text::{Document, Styling};
use floem::views::editor::text_document::TextDocument;
use serde_json::Value;
use syntect::highlighting::{
    FontStyle, HighlightState, Highlighter, RangedHighlightIterator, ScopeSelectors, StyleModifier, Theme, ThemeItem,
    ThemeSettings,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxDefinition, SyntaxReference, SyntaxSet};

use crate::widgets::MONO_FONT;

/// The grammars the window adds to syntect's own, written for it (`assets/syntaxes`, NOTICE says so): the languages
/// VS Code colours that syntect's set leaves plain.
const GRAMMARS: &[(&str, &str)] = &[
    ("TypeScript", include_str!("../assets/syntaxes/TypeScript.sublime-syntax")),
    ("TypeScript JSX", include_str!("../assets/syntaxes/TypeScriptReact.sublime-syntax")),
    ("JavaScript JSX", include_str!("../assets/syntaxes/JavaScriptReact.sublime-syntax")),
    ("TOML", include_str!("../assets/syntaxes/TOML.sublime-syntax")),
    ("Dockerfile", include_str!("../assets/syntaxes/Dockerfile.sublime-syntax")),
    ("Vue", include_str!("../assets/syntaxes/Vue.sublime-syntax")),
    ("Svelte", include_str!("../assets/syntaxes/Svelte.sublime-syntax")),
    ("Kotlin", include_str!("../assets/syntaxes/Kotlin.sublime-syntax")),
    ("PowerShell", include_str!("../assets/syntaxes/PowerShell.sublime-syntax")),
    ("Terraform", include_str!("../assets/syntaxes/Terraform.sublime-syntax")),
    ("GraphQL", include_str!("../assets/syntaxes/GraphQL.sublime-syntax")),
];

/// Every grammar: syntect's, then the window's (found first by a file ending both have). Linked once, the first
/// time one is wanted; the window starts that off its own thread when it opens.
pub static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(|| {
    let mut set = SyntaxSet::load_defaults_newlines().into_builder();
    for (_, text) in GRAMMARS {
        // One that does not load is left out (a test loads each).
        if let Ok(grammar) = SyntaxDefinition::load_from_str(text, true, None) {
            set.add(grammar);
        }
    }
    set.build()
});

/// A theme's `tokenColors` as syntect's theme (the rules without a scope are the editor's own colours).
pub fn theme_of(json: &Value) -> Theme {
    let hex = |v: &Value| v.as_str().and_then(crate::colors::hex).map(to_syntect);
    // What no rule colours is the editor's foreground, as in VS Code.
    let fg = json["colors"]["editor.foreground"].as_str().or(json["colors"]["foreground"].as_str());
    let dark = !matches!(json["type"].as_str(), Some("light" | "hcLight"));
    let fallback = if dark { "#D4D4D4" } else { "#000000" };
    let settings = ThemeSettings {
        foreground: fg.and_then(crate::colors::hex).or(crate::colors::hex(fallback)).map(to_syntect),
        ..ThemeSettings::default()
    };
    let mut theme = Theme { settings, ..Theme::default() };
    for rule in json["tokenColors"].as_array().into_iter().flatten() {
        let s = &rule["settings"];
        let font_style = s["fontStyle"].as_str().map(|f| {
            let mut out = FontStyle::empty();
            for w in f.split_whitespace() {
                match w {
                    "bold" => out |= FontStyle::BOLD,
                    "italic" => out |= FontStyle::ITALIC,
                    "underline" => out |= FontStyle::UNDERLINE,
                    _ => {}
                }
            }
            out
        });
        let style = StyleModifier { foreground: hex(&s["foreground"]), background: hex(&s["background"]), font_style };
        let scopes = match &rule["scope"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            _ => {
                if style.foreground.is_some() {
                    theme.settings.foreground = style.foreground;
                }
                continue;
            }
        };
        if let Ok(scope) = ScopeSelectors::from_str(&scopes) {
            theme.scopes.push(ThemeItem { scope, style });
        }
    }
    theme
}

fn to_syntect(c: Color) -> syntect::highlighting::Color {
    syntect::highlighting::Color { r: c.r, g: c.g, b: c.b, a: c.a }
}

/// The grammar for a file, by its name (else its first line, as `#!/bin/sh`); none for plain text.
pub fn syntax_for(path: &str, first_line: &str) -> Option<&'static SyntaxReference> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or(name);
    let s = SYNTAXES.find_syntax_by_extension(ext).or_else(|| SYNTAXES.find_syntax_by_first_line(first_line))?;
    (s.name != "Plain Text").then_some(s)
}

/// The grammar a fence names: a language's name or a file ending (`rust`, `rs`, `ts`), or what answers often call it.
pub fn syntax_named(lang: &str) -> Option<&'static SyntaxReference> {
    let lang = match lang {
        "" => return None,
        "typescriptreact" => "tsx",
        "javascriptreact" => "jsx",
        "docker" | "containerfile" => "dockerfile",
        "pwsh" | "ps" | "posh" => "ps1",
        "hcl" | "terraform" => "tf",
        "shell" | "shellscript" | "zsh" | "console" => "sh",
        "golang" => "go",
        other => other,
    };
    let s = SYNTAXES.find_syntax_by_token(lang).or_else(|| syntax_for(&format!("a.{lang}"), ""))?;
    (s.name != "Plain Text").then_some(s)
}

/// A run of a fenced block's line in its colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub range: std::ops::Range<usize>,
    pub colour: Color,
    pub bold: bool,
    pub italic: bool,
}

/// A line of a fenced block: its text, its runs, and a number of its own, another each time the line is parsed
/// (so what draws it knows a line it has drawn from one that changed).
#[derive(Debug, PartialEq)]
pub struct Line {
    pub id: u64,
    pub text: String,
    pub runs: Vec<Run>,
}

/// A line's minimap blocks, and whether they are of the line as it is now.
type MiniLine = (bool, Rc<[Block]>);

/// A run of a line's characters as the minimap draws it: its first column and the column after its last (a tab
/// counted as the columns it is drawn as), and its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub from: u16,
    pub to: u16,
    pub colour: Color,
}

/// A line's runs as the minimap draws them, as VS Code's: each character that is not white space by its column (a
/// tab goes to its next stop), in its run's colour (`plain` outside the runs), those side by side in one colour as
/// one block, and nothing from column `most` on.
pub fn blocks(
    text: &str,
    runs: &[(std::ops::Range<usize>, Color)],
    tab: usize,
    most: usize,
    plain: Color,
) -> Vec<Block> {
    let tab = tab.max(1);
    let (mut out, mut col, mut r) = (Vec::<Block>::new(), 0usize, 0usize);
    for (i, ch) in text.char_indices() {
        if col >= most || ch == '\n' || ch == '\r' {
            break;
        }
        if ch == '\t' {
            col += tab - col % tab;
            continue;
        }
        if ch.is_whitespace() {
            col += 1;
            continue;
        }
        while r < runs.len() && runs[r].0.end <= i {
            r += 1;
        }
        let colour = runs.get(r).filter(|run| run.0.start <= i).map_or(plain, |run| run.1);
        match out.last_mut() {
            Some(b) if usize::from(b.to) == col && b.colour == colour => b.to += 1,
            _ => out.push(Block { from: col as u16, to: col as u16 + 1, colour }),
        }
        col += 1;
    }
    out
}

/// A line as it was parsed: whether a line follows it, and the parse after it.
struct Kept {
    line: Rc<Line>,
    ended: bool,
    after: Option<(ParseState, HighlightState)>,
}

/// A fenced block's lines in their colours, kept a line at a time: while the block is being written, only the
/// lines that changed (its last) are parsed again, and the others are the very lines given before.
pub struct Snippet {
    syntax: Option<&'static SyntaxReference>,
    theme: Option<Rc<Theme>>,
    lines: Vec<Kept>,
    next: u64,
}

impl Snippet {
    pub fn new(lang: &str) -> Snippet {
        Snippet { syntax: syntax_named(lang), theme: None, lines: Vec::new(), next: 0 }
    }

    /// The text's lines with their runs in the theme's colours (no runs for a language not known: drawn plain).
    pub fn lines(&mut self, text: &str, theme: &Rc<Theme>) -> Vec<Rc<Line>> {
        if !self.theme.as_ref().is_some_and(|t| Rc::ptr_eq(t, theme)) {
            self.theme = Some(theme.clone());
            self.lines.clear();
        }
        let highlighter = Highlighter::new(theme);
        let mut count = 0;
        for (n, raw) in text.split_inclusive('\n').enumerate() {
            count = n + 1;
            let ended = raw.ends_with('\n');
            let shown = raw.strip_suffix('\n').unwrap_or(raw);
            if self.lines.get(n).is_some_and(|k| k.ended == ended && k.line.text == shown) {
                continue;
            }
            self.lines.truncate(n);
            let (mut runs, mut after) = (Vec::new(), None);
            if let Some(syntax) = self.syntax {
                let (mut ps, mut hs) = match n.checked_sub(1).and_then(|p| self.lines[p].after.clone()) {
                    Some(before) => before,
                    None => (ParseState::new(syntax), HighlightState::new(&highlighter, ScopeStack::new())),
                };
                if let Ok(ops) = ps.parse_line(raw, &SYNTAXES) {
                    for (s, _, range) in RangedHighlightIterator::new(&mut hs, &ops, raw, &highlighter) {
                        // The line's end is not drawn.
                        let range = range.start.min(shown.len())..range.end.min(shown.len());
                        if !range.is_empty() {
                            runs.push(Run {
                                range,
                                colour: Color::rgba8(s.foreground.r, s.foreground.g, s.foreground.b, s.foreground.a),
                                bold: s.font_style.contains(FontStyle::BOLD),
                                italic: s.font_style.contains(FontStyle::ITALIC),
                            });
                        }
                    }
                }
                after = Some((ps, hs));
            }
            self.next += 1;
            let line = Rc::new(Line { id: self.next, text: shown.to_string(), runs });
            self.lines.push(Kept { line, ended, after });
        }
        self.lines.truncate(count);
        self.lines.iter().map(|k| k.line.clone()).collect()
    }
}

/// A parse's state after a line: the grammar's, and the theme's highlighter's.
type State = (ParseState, HighlightState);

/// A line's runs with their style.
type LineRuns = Rc<[(std::ops::Range<usize>, syntect::highlighting::Style)]>;

/// A line drawn at most this many lines past the parse is parsed up to at once. One further is guessed, and the
/// parse goes on to it a slice at a time (VS Code colours a viewport far into a file before its tokens reach it so).
const AHEAD: usize = 200;
/// A guess starts at most this many lines above its line, at a line that is not indented.
const LEAD: usize = 100;
/// How long a slice of the parse runs on the UI thread (the minimap's budget).
const SLICE: Duration = Duration::from_millis(4);
/// Lines parsed between looks at the clock.
const CHUNK: usize = 16;

/// How far a line's kept runs can be trusted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trust {
    /// Parsed from the state the lines above it end in.
    Sure,
    /// Parsed before an edit above it: sure again once the parse after the edit ends a line as it did before.
    Edited,
    /// Parsed from a guessed state, the line drawn far past the parse: drawn until the parse reaches it.
    Guessed,
}

/// A line's runs as last worked out.
#[derive(Clone)]
struct Known {
    trust: Trust,
    runs: LineRuns,
}

/// How far a file's parse is. Its tab keeps it, so a tab come back to (or another editor of the file) starts from it.
#[derive(Default)]
struct Parsed {
    /// The state after each line (`after[n]` is the state at the start of line n + 1). Those before `sure` are of
    /// the text as it is. The others, but those of `unknown`, are the states the lines ended in before the last
    /// edits above them: once a line parsed again ends in the state it ended in before, the lines after it end as
    /// before too, up to the next lines edited.
    after: Vec<State>,
    sure: usize,
    /// The lines edited since they were parsed, whose states are of no use (the span of them all).
    unknown: std::ops::Range<usize>,
    /// Where the states after `sure` stop following on from one another: those from it on are of a parse before
    /// the last edit (it came before that parse got to them). A line ending as before has the lines after it end
    /// as before only up to it.
    seam: Option<usize>,
    /// The runs of each line drawn, by line.
    runs: Vec<Option<Known>>,
    /// The furthest line drawn past the parse: the parse goes on to it a slice at a time.
    want: Option<usize>,
    /// The guessed state at the start of the line after the last one guessed, so lines drawn one after another are
    /// guessed on from the one before.
    guess: Option<(usize, State)>,
    /// A line drawn got other runs since: the editor lays its lines out again.
    redraw: bool,
}

/// The state at the start of a file.
fn fresh(syntax: &SyntaxReference, hl: &Highlighter) -> State {
    (ParseState::new(syntax), HighlightState::new(hl, ScopeStack::new()))
}

/// Lines `from..to` of a list by line replaced by `new` lines of `filler` (the list may stop before them; it then
/// stops at `from`). The same count in place of as many moves nothing.
fn splice<T: Clone>(list: &mut Vec<T>, from: usize, to: usize, new: usize, filler: impl Fn(&[T]) -> T) {
    if list.len() < to {
        list.truncate(from);
        return;
    }
    let filler = filler(list);
    list.splice(from..to, std::iter::repeat_n(filler, new));
}

/// The font the editor's lines are laid out with, and where its rulers stand (in pixels from the text's start).
struct Look {
    family: Vec<FamilyOwned>,
    size: f32,
    weight: Weight,
    line_height: f32,
    rulers: Vec<f64>,
    ruler: Color,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            family: FamilyOwned::parse_list(&MONO_FONT).collect(),
            size: 14.0,
            weight: Weight::NORMAL,
            line_height: 19.0,
            rulers: Vec::new(),
            ruler: Color::TRANSPARENT,
        }
    }
}

/// The editor's styling: VS Code's font and sizes, and each line's colours from its grammar and the theme.
pub struct Colours {
    doc: Rc<TextDocument>,
    syntax: Cell<Option<&'static SyntaxReference>>,
    theme: RefCell<Theme>,
    parsed: RefCell<Parsed>,
    id: Cell<u64>,
    look: RefCell<Look>,
    /// How many columns a tab is drawn as: the file's indentation's (`indent.rs`).
    tab: Cell<usize>,
    /// The file's path, by which its decorations are found (`decor.rs`).
    path: String,
    /// The minimap's runs of each line worked out, and whether they are of the line as it is now (`minimap`).
    mini: RefCell<Vec<Option<MiniLine>>>,
    /// The text as it was last seen, by which an edit's lines are found.
    seen: RefCell<Rope>,
    /// Itself, for the timer of the parse's next slice.
    me: Weak<Colours>,
    /// Whether a slice of the parse waits for its timer.
    armed: Cell<bool>,
    /// How many lines the grammar parsed, and how many slices' timers were armed, all told (the tests count the
    /// work by them).
    parsed_lines: Cell<u64>,
    timers: Cell<u64>,
}

impl Colours {
    pub fn new(doc: Rc<TextDocument>, path: &str) -> Rc<Colours> {
        let first = doc.rope_text().line_content(0).to_string();
        let seen = RefCell::new(doc.text());
        let colours = Rc::new_cyclic(|me| Colours {
            doc,
            syntax: Cell::new(syntax_for(path, &first)),
            theme: RefCell::new(Theme::default()),
            parsed: RefCell::new(Parsed::default()),
            id: Cell::new(1),
            look: RefCell::new(Look::default()),
            tab: Cell::new(4),
            path: path.to_string(),
            mini: RefCell::new(Vec::new()),
            seen,
            me: me.clone(),
            armed: Cell::new(false),
            parsed_lines: Cell::new(0),
            timers: Cell::new(0),
        });
        // Each edit followed, whoever shows the text.
        let me = Rc::downgrade(&colours);
        colours.doc.add_on_update(move |u| {
            if let Some(me) = me.upgrade() {
                me.edited(u.deltas());
            }
        });
        colours
    }

    /// Another grammar (its language picked, or found again): every line coloured again. False: it was this one.
    pub fn set_syntax(&self, syntax: Option<&'static SyntaxReference>) -> bool {
        if self.syntax.get().map(std::ptr::from_ref) == syntax.map(std::ptr::from_ref) {
            return false;
        }
        self.syntax.set(syntax);
        self.parse_again();
        true
    }

    /// Another theme: every line coloured again. The theme it has (its tab come back to): the parse stands.
    pub fn set_theme(&self, theme: Theme) {
        if *self.theme.borrow() == theme {
            return;
        }
        *self.theme.borrow_mut() = theme;
        self.parse_again();
    }

    /// Nothing parsed kept: every line coloured again.
    fn parse_again(&self) {
        *self.parsed.borrow_mut() = Parsed::default();
        self.mini_stale(0);
        self.id.set(self.id.get() + 1);
    }

    /// The editor's font and rulers (`editor/options.rs`): every line laid out again with them.
    pub fn set_look(&self, font: &crate::editor::options::Font, rulers: &[usize], ruler: Color) {
        let width = font.char_width();
        *self.look.borrow_mut() = Look {
            family: font.families(),
            size: font.size,
            weight: Weight(font.weight),
            line_height: font.line_height,
            rulers: rulers.iter().map(|c| *c as f64 * width).collect(),
            ruler,
        };
        self.id.set(self.id.get() + 1);
    }

    /// A tab drawn `columns` wide; the editor drawn again with `update_styling`.
    pub fn set_tab_width(&self, columns: usize) {
        self.tab.set(columns.max(1));
        self.mini_stale(0);
        self.id.set(self.id.get() + 1);
    }

    pub fn tab_width_is(&self, columns: usize) -> bool {
        self.tab.get() == columns.max(1)
    }

    /// The text edited (the document's deltas, as it says them after an edit). The parse goes on from the edit's
    /// first line; the lines after it keep their runs and the states they ended in, so the parse stops as soon as a
    /// line ends as it did before.
    fn edited<'a>(&self, deltas: impl Iterator<Item = &'a RopeDelta>) {
        let text = self.doc.text();
        // (Followed already: a line was laid out between the edit and its word of it.)
        if text.ptr_eq(&self.seen.borrow()) {
            return;
        }
        // What every delta left as it was at the start and at the end of the text.
        let (mut head, mut tail) = (usize::MAX, usize::MAX);
        for d in deltas {
            let (iv, _) = d.summary();
            head = head.min(iv.start);
            tail = tail.min(d.base_len.saturating_sub(iv.end));
        }
        if head == usize::MAX {
            return self.follow();
        }
        self.changed(text, head, tail);
    }

    /// The text followed, if it is not the one last seen. The editor lays out its lines as soon as the text
    /// changes, before the document tells of the edit: the edit is then found by comparing the two texts.
    fn follow(&self) {
        let text = self.doc.text();
        let (head, tail) = {
            let seen = self.seen.borrow();
            if text.ptr_eq(&seen) {
                return;
            }
            RopeScanner::new(&seen, &text).find_min_diff_range()
        };
        self.changed(text, head, tail);
    }

    /// The text is another, alike for `head` bytes from its start and `tail` bytes from its end.
    fn changed(&self, text: Rope, head: usize, tail: usize) {
        let was = std::mem::replace(&mut *self.seen.borrow_mut(), text.clone());
        let (was, text) = (RopeTextVal::new(was), RopeTextVal::new(text));
        let len = text.len();
        let head = head.min(len);
        let first = text.line_of_offset(head);
        let last = text.line_of_offset(len.saturating_sub(tail).max(head));
        let moved = text.last_line() as isize - was.last_line() as isize;
        self.edit(first, last, moved);
    }

    /// Lines `first` to `last` of the text are new, in place of those to `last - moved` before it; the lines after
    /// them moved by `moved`.
    fn edit(&self, first: usize, last: usize, moved: isize) {
        // The first line after the edit, as the text was; where a line of the text as it was is now.
        let past = (last as isize - moved).max(first as isize) as usize + 1;
        let new = last + 1 - first;
        let now = |n: usize, edited: usize| match n {
            n if n < first => n,
            n if n < past => edited,
            n => (n as isize + moved) as usize,
        };
        {
            let mut p = self.parsed.borrow_mut();
            let p = &mut *p;
            let unknown = if p.unknown.is_empty() {
                first..last + 1
            } else {
                now(p.unknown.start, first).min(first)..now(p.unknown.end, last + 1).max(last + 1)
            };
            // The parse had got past the edit: the states from where it had got to are of an older parse than
            // those the parse after the edit will give the lines before it. Of two such places, the states from
            // the further one on are let go, so there is only ever one.
            let seam = (p.sure > first).then(|| now(p.sure, first));
            let older = p.seam.map(|s| now(s, first));
            splice(&mut p.after, first, past, new, |a| a[first].clone());
            p.sure = p.sure.min(first).min(p.after.len());
            p.seam = match (seam, older) {
                (Some(s), Some(o)) if o > s => {
                    p.after.truncate(o);
                    Some(s)
                }
                (s, o) => s.or(o),
            };
            p.seam = p.seam.filter(|&s| s > p.sure && s < p.after.len());
            p.unknown = unknown.start..unknown.end.min(p.after.len());
            p.guess = None;
            p.want = p.want.map(|w| now(w, last));
            splice(&mut p.runs, first, past, new, |_| None);
            for k in p.runs.iter_mut().skip(last + 1).flatten() {
                if k.trust == Trust::Sure {
                    k.trust = Trust::Edited;
                }
            }
        }
        // The minimap's blocks of the lines edited are drawn as they were until worked out again, so it does not
        // blink while typing.
        let mut mini = self.mini.borrow_mut();
        let was: Vec<_> = mini.get(first..past.min(mini.len())).unwrap_or_default().to_vec();
        splice(&mut mini, first, past, new, |_| None);
        for (slot, was) in mini.iter_mut().skip(first).zip(was.into_iter().take(new)) {
            *slot = was.map(|(_, blocks)| (false, blocks));
        }
        drop(mini);
        self.id.set(self.id.get() + 1);
    }

    /// The minimap's runs of the lines from `line` on are no longer those of the text. They are still drawn until
    /// they are worked out again, so the minimap does not blink while typing.
    fn mini_stale(&self, line: usize) {
        for kept in self.mini.borrow_mut().iter_mut().skip(line).flatten() {
            kept.0 = false;
        }
    }

    /// The minimap's runs of a line (`blocks`, at most `most` columns), kept until the line's runs change. They are
    /// worked out only when `work` is true; otherwise the ones kept are given, even from before the last edit (false
    /// then: not of the line as it is now), or none.
    pub fn minimap(&self, line: usize, most: usize, work: bool) -> (Option<Rc<[Block]>>, bool) {
        self.follow();
        let kept = self.mini.borrow().get(line).cloned().flatten();
        if let Some((fresh, kept)) = kept
            && (fresh || !work)
        {
            if fresh && work {
                self.unsure(line);
            }
            return (Some(kept), fresh);
        }
        if !work {
            return (None, false);
        }
        let colour = |c: syntect::highlighting::Color| Color::rgba8(c.r, c.g, c.b, c.a);
        let plain = self.theme.borrow().settings.foreground.map_or(Color::rgb8(0xD4, 0xD4, 0xD4), colour);
        let runs: Vec<_> = self.runs(line).0.iter().map(|(r, s)| (r.clone(), colour(s.foreground))).collect();
        let text = self.doc.rope_text();
        let made: Rc<[Block]> = blocks(&text.line_content(line), &runs, self.tab.get(), most, plain).into();
        let mut mini = self.mini.borrow_mut();
        if mini.len() <= line {
            mini.resize(line + 1, None);
        }
        mini[line] = Some((true, made.clone()));
        (Some(made), true)
    }

    /// A line drawn from runs that are not sure yet: the parse goes on to it.
    fn unsure(&self, line: usize) {
        let mut p = self.parsed.borrow_mut();
        if p.runs.get(line).and_then(Option::as_ref).is_some_and(|k| k.trust != Trust::Sure) {
            self.want(&mut p, line);
        }
    }

    /// The runs of a line with their style, and whether they are sure. A line near the parse's end is parsed up to;
    /// one further is drawn with the runs it had or with a guess, and the parse goes on to it a slice at a time.
    fn runs(&self, line: usize) -> (LineRuns, bool) {
        let Some(syntax) = self.syntax.get() else { return (Rc::from([]), true) };
        self.follow();
        let mut p = self.parsed.borrow_mut();
        let p = &mut *p;
        let kept = p.runs.get(line).cloned().flatten();
        if let Some(k) = &kept
            && k.trust == Trust::Sure
        {
            return (k.runs.clone(), true);
        }
        let far = line > p.sure + AHEAD;
        if far {
            self.want(p, line);
            if let Some(k) = kept {
                return (k.runs, false);
            }
        }
        let theme = self.theme.borrow();
        let hl = Highlighter::new(&theme);
        let text = self.doc.rope_text();
        if far {
            return (self.guess(p, syntax, &hl, &text, line), false);
        }
        while p.sure <= line {
            self.parse_next(p, syntax, &hl, &text, Some(line));
        }
        // Lines drawn before got other runs on the way: they are laid out again by the next slice.
        if p.redraw {
            self.arm();
        }
        if let Some(k) = p.runs.get(line).cloned().flatten()
            && k.trust == Trust::Sure
        {
            return (k.runs, true);
        }
        // Parsed, but not drawn since: parsed again from the state before it.
        let start = match line.checked_sub(1) {
            Some(before) => p.after[before].clone(),
            None => fresh(syntax, &hl),
        };
        let (runs, _) = self.parse_line(&hl, &text.line_content(line), start);
        self.keep(p, line, runs.clone(), true);
        (runs, true)
    }

    /// A line parsed from a state: its runs, and the state after it.
    fn parse_line(&self, hl: &Highlighter, content: &str, mut state: State) -> (LineRuns, State) {
        self.parsed_lines.set(self.parsed_lines.get() + 1);
        let (ps, hs) = &mut state;
        let runs = match ps.parse_line(content, &SYNTAXES) {
            Ok(ops) => RangedHighlightIterator::new(hs, &ops, content, hl).map(|(s, _, r)| (r, s)).collect(),
            Err(_) => Rc::from([]),
        };
        (runs, state)
    }

    /// The line after the parse's end parsed. Its runs kept are made sure (laid out again if they were others);
    /// `drawn` is the line being drawn, kept even if it was not before.
    fn parse_next(
        &self,
        p: &mut Parsed,
        syntax: &SyntaxReference,
        hl: &Highlighter,
        text: &RopeTextVal,
        drawn: Option<usize>,
    ) {
        let n = p.sure;
        let start = match n.checked_sub(1) {
            Some(before) => p.after[before].clone(),
            None => fresh(syntax, hl),
        };
        let (runs, end) = self.parse_line(hl, &text.line_content(n), start);
        let as_before = !p.unknown.contains(&n) && p.after.get(n).is_some_and(|s| *s == end);
        if as_before {
            // The lines after it end as before, up to those edited and to where an older parse's states start.
            let to = p.seam.unwrap_or(usize::MAX).min(p.after.len());
            p.sure = if p.unknown.start > n { p.unknown.start.min(to) } else { to };
        } else {
            match p.after.get_mut(n) {
                Some(s) => *s = end,
                None => p.after.push(end),
            }
            p.sure = n + 1;
        }
        if p.seam.is_some_and(|s| s <= p.sure) {
            p.seam = None;
        }
        if p.unknown.end <= p.sure {
            p.unknown = 0..0;
        } else {
            p.unknown.start = p.unknown.start.max(p.sure);
        }
        self.keep(p, n, runs, drawn == Some(n));
        if as_before {
            self.settle(p, hl, text, n + 1);
        }
    }

    /// The parse took the states from before an edit from line `from` on, up to where it is now: the runs kept of
    /// those lines are sure, and the guessed ones are worked out again.
    fn settle(&self, p: &mut Parsed, hl: &Highlighter, text: &RopeTextVal, from: usize) {
        for m in from..p.sure.min(p.runs.len()) {
            match p.runs[m].as_ref().map(|k| k.trust) {
                Some(Trust::Edited) => {
                    if let Some(k) = p.runs[m].as_mut() {
                        k.trust = Trust::Sure;
                    }
                }
                Some(Trust::Guessed) => {
                    let (runs, _) = self.parse_line(hl, &text.line_content(m), p.after[m - 1].clone());
                    self.keep(p, m, runs, false);
                }
                _ => {}
            }
        }
    }

    /// A line's runs as the parse found them. Kept ones that differ are replaced (the editor and the minimap draw
    /// them again, unless the line is being drawn now); `drawn` keeps them even if none were.
    fn keep(&self, p: &mut Parsed, n: usize, runs: LineRuns, drawn: bool) {
        match p.runs.get_mut(n) {
            Some(Some(k)) => {
                if k.runs != runs {
                    k.runs = runs;
                    p.redraw |= !drawn;
                    if let Some(Some(m)) = self.mini.borrow_mut().get_mut(n) {
                        m.0 = false;
                    }
                }
                k.trust = Trust::Sure;
            }
            _ if drawn => {
                if p.runs.len() <= n {
                    p.runs.resize(n + 1, None);
                }
                p.runs[n] = Some(Known { trust: Trust::Sure, runs });
            }
            _ => {}
        }
    }

    /// The runs of a line far past the parse, from a guessed state: the one after the line guessed before it, the
    /// one it started in before an edit above it, or else a fresh one from the nearest line above that is not
    /// indented.
    fn guess(
        &self,
        p: &mut Parsed,
        syntax: &SyntaxReference,
        hl: &Highlighter,
        text: &RopeTextVal,
        line: usize,
    ) -> LineRuns {
        let before = line.checked_sub(1).filter(|b| !p.unknown.contains(b)).and_then(|b| p.after.get(b));
        let (from, mut state) = match (p.guess.take(), before) {
            (Some((n, s)), _) if n == line => (line, s),
            (_, Some(s)) => (line, s.clone()),
            _ => {
                let top = line.saturating_sub(LEAD);
                let margin = |l: usize| text.line_content(l).starts_with(|c: char| !c.is_whitespace());
                ((top..=line).rev().find(|l| margin(*l)).unwrap_or(top), fresh(syntax, hl))
            }
        };
        let mut runs: LineRuns = Rc::from([]);
        for n in from..=line {
            (runs, state) = self.parse_line(hl, &text.line_content(n), state);
        }
        p.guess = Some((line + 1, state));
        if p.runs.len() <= line {
            p.runs.resize(line + 1, None);
        }
        p.runs[line] = Some(Known { trust: Trust::Guessed, runs: runs.clone() });
        runs
    }

    /// A line drawn past the parse: the parse goes on to it.
    fn want(&self, p: &mut Parsed, line: usize) {
        p.want = Some(p.want.map_or(line, |w| w.max(line)));
        self.arm();
    }

    /// The parse's next slice, a moment from now (one waits at a time).
    fn arm(&self) {
        if self.armed.replace(true) {
            return;
        }
        self.timers.set(self.timers.get() + 1);
        let me = self.me.clone();
        floem::action::exec_after(Duration::from_millis(1), move |_| {
            let Some(me) = me.upgrade() else { return };
            me.armed.set(false);
            if me.catch_up(SLICE) {
                me.arm();
            }
        });
    }

    /// A slice of the parse, for about `budget`, toward the furthest line drawn past it; the editor lays its lines
    /// out again when one drawn got other runs. True: there is more to parse.
    pub fn catch_up(&self, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        self.follow();
        let (redraw, more) = {
            let Some(syntax) = self.syntax.get() else { return false };
            let mut p = self.parsed.borrow_mut();
            let p = &mut *p;
            let theme = self.theme.borrow();
            let hl = Highlighter::new(&theme);
            let text = self.doc.rope_text();
            let last = text.last_line();
            'slice: while let Some(want) = p.want.map(|w| w.min(last)) {
                for _ in 0..CHUNK {
                    if p.sure > want {
                        p.want = None;
                        break 'slice;
                    }
                    self.parse_next(p, syntax, &hl, &text, None);
                }
                if Instant::now() >= deadline {
                    break;
                }
            }
            (std::mem::take(&mut p.redraw), p.want.is_some())
        };
        // (Nothing borrowed: laying out again colours lines.)
        if redraw {
            floem::reactive::SignalUpdate::try_update(&self.doc.cache_rev(), |r| *r += 1);
        }
        more
    }
}

impl Styling for Colours {
    fn id(&self) -> u64 {
        self.id.get()
    }

    fn font_size(&self, _: EditorId, _: usize) -> usize {
        self.look.borrow().size.round() as usize
    }

    fn line_height(&self, _: EditorId, _: usize) -> f32 {
        self.look.borrow().line_height
    }

    fn font_family(&self, _: EditorId, _: usize) -> Cow<'_, [FamilyOwned]> {
        Cow::Owned(self.look.borrow().family.clone())
    }

    fn weight(&self, _: EditorId, _: usize) -> Weight {
        self.look.borrow().weight
    }

    fn italic_style(&self, _: EditorId, _: usize) -> FontSlant {
        FontSlant::Normal
    }

    fn stretch(&self, _: EditorId, _: usize) -> Stretch {
        Stretch::Normal
    }

    fn tab_width(&self, _: EditorId, _: usize) -> usize {
        self.tab.get()
    }

    fn apply_attr_styles(&self, edid: EditorId, es: &EditorStyle, line: usize, default: Attrs, attrs: &mut AttrsList) {
        let phantom = crate::decor::phantom_line(&self.doc, &self.path, edid, es, line);
        let (runs, _) = self.runs(line);
        let mut spans = Vec::with_capacity(runs.len().max(1));
        if runs.is_empty() {
            // Plain text: the editor's own foreground.
            if let Some(f) = self.theme.borrow().settings.foreground {
                let len = self.doc.rope_text().line_content(line).len();
                spans.push((0..len, default.color(Color::rgba8(f.r, f.g, f.b, f.a))));
            }
        }
        for (range, style) in runs.iter().cloned() {
            let f = style.foreground;
            let mut a = default.color(Color::rgba8(f.r, f.g, f.b, f.a));
            if style.font_style.contains(FontStyle::BOLD) {
                a = a.weight(Weight::BOLD);
            }
            if style.font_style.contains(FontStyle::ITALIC) && *crate::widgets::ITALIC {
                a = a.style(FontSlant::Italic);
            }
            spans.push((range, a));
        }
        crate::decor::attrs(&self.path, line, &phantom, spans, default, attrs);
    }

    fn apply_layout_styles(&self, edid: EditorId, _: &EditorStyle, line: usize, layout: &mut TextLayoutLine) {
        let len = self.doc.rope_text().line_end_col(line, true);
        let height = self.line_height(edid, line) as f64;
        crate::decor::layout(&self.path, line, len, height, layout);
        let look = self.look.borrow();
        // Down every row of a wrapped line too.
        let rows = layout.text.size().height.max(height);
        for x in &look.rulers {
            layout.extra_style.push(LineExtraStyle {
                x: *x,
                y: 0.0,
                width: Some(1.0),
                height: rows,
                bg_color: Some(look.ruler),
                under_line: None,
                wave_line: None,
            });
        }
    }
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
    use floem::reactive::SignalGet;

    #[test]
    fn the_minimaps_blocks_are_the_runs_without_white_space_by_column() {
        let (red, blue, plain) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255), Color::rgb8(9, 9, 9));
        let block = |from, to, colour| Block { from, to, colour };
        // "fn ab" with "fn" red and "ab" blue: two blocks, the space between them none.
        assert_eq!(
            blocks("fn ab\n", &[(0..2, red), (2..5, blue)], 4, 120, plain),
            [block(0, 2, red), block(3, 5, blue)]
        );
        // A tab goes to its stop; outside the runs the plain colour; runs of one colour side by side join.
        assert_eq!(blocks("\tx", &[], 4, 120, plain), [block(4, 5, plain)]);
        assert_eq!(blocks("ab", &[(0..1, red), (1..2, red)], 4, 120, plain), [block(0, 2, red)]);
        // Nothing past the most columns.
        assert_eq!(blocks("abcdef", &[], 4, 3, plain), [block(0, 3, plain)]);
    }

    #[test]
    fn the_minimap_keeps_a_lines_blocks_until_an_edit_reaches_it() {
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        let scope = floem::reactive::Scope::new();
        let doc = Rc::new(TextDocument::new(scope, "a\nb\nc\n"));
        let colours = Colours::new(doc.clone(), "x.txt");
        assert_eq!(colours.minimap(1, 120, false), (None, false), "not worked out without work");
        let (made, fresh) = colours.minimap(1, 120, true);
        assert!(fresh && made.is_some());
        assert!(colours.minimap(1, 120, false).1, "kept");
        doc.edit_single(Selection::caret(4), "z", EditType::InsertChars);
        assert!(colours.minimap(1, 120, false).1, "an edit below leaves it");
        doc.edit_single(Selection::caret(3), "z", EditType::InsertChars);
        let (kept, fresh) = colours.minimap(1, 120, false);
        assert!(kept.is_some() && !fresh, "an edit of it: drawn as it was until worked out again");
        assert!(colours.minimap(1, 120, true).1);
    }

    #[test]
    fn a_file_gets_its_grammar_by_name_or_first_line() {
        assert_eq!(syntax_for("src/main.rs", "").map(|s| s.name.as_str()), Some("Rust"));
        assert_eq!(syntax_for("run", "#!/bin/bash").map(|s| s.name.as_str()), Some("Bourne Again Shell (bash)"));
        assert!(syntax_for("notes.txt", "hello").is_none());
    }

    #[test]
    fn a_fence_names_its_grammar_as_answers_do() {
        let name = |lang| syntax_named(lang).map(|s| s.name.as_str());
        assert_eq!(name("rust"), Some("Rust"));
        assert_eq!(name("rs"), Some("Rust"));
        assert_eq!(name("python"), Some("Python"));
        assert_eq!(name("ts"), Some("TypeScript"));
        assert_eq!(name("typescript"), Some("TypeScript"));
        assert_eq!(name("tsx"), Some("TypeScript JSX"));
        assert_eq!(name("typescriptreact"), Some("TypeScript JSX"));
        assert_eq!(name("jsx"), Some("JavaScript JSX"));
        assert_eq!(name("toml"), Some("TOML"));
        assert_eq!(name("docker"), Some("Dockerfile"));
        assert_eq!(name("dockerfile"), Some("Dockerfile"));
        assert_eq!(name("kotlin"), Some("Kotlin"));
        assert_eq!(name("kt"), Some("Kotlin"));
        assert_eq!(name("powershell"), Some("PowerShell"));
        assert_eq!(name("pwsh"), Some("PowerShell"));
        assert_eq!(name("hcl"), Some("Terraform"));
        assert_eq!(name("terraform"), Some("Terraform"));
        assert_eq!(name("graphql"), Some("GraphQL"));
        assert_eq!(name("gql"), Some("GraphQL"));
        assert_eq!(name("vue"), Some("Vue"));
        assert_eq!(name("svelte"), Some("Svelte"));
        assert_eq!(name("bash"), Some("Bourne Again Shell (bash)"));
        assert_eq!(name("shell"), Some("Bourne Again Shell (bash)"));
        assert_eq!(name("json"), Some("JSON"));
        assert!(name("yaml").is_some() && name("go").is_some() && name("golang").is_some());
        assert!(name("").is_none() && name("no-such-language").is_none());
    }

    #[test]
    fn a_fenced_block_is_coloured_and_only_its_new_lines_parsed_again() {
        let all = ca_themes::built_in();
        let theme = Rc::new(theme_of(&ca_themes::chosen(&all, "dark-modern", true).json));
        let text = "// a note\nfn main() {\n\n    let a = 1;\n}";
        let whole = Snippet::new("rust").lines(text, &theme);
        let texts: Vec<&str> = whole.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["// a note", "fn main() {", "", "    let a = 1;", "}"]);
        let colour = |l: &Line, at: usize| l.runs.iter().find(|r| r.range.contains(&at)).map(|r| r.colour);
        // Dark Modern's comments are green, #6A9955; a keyword is not.
        assert_eq!(colour(&whole[0], 0), Some(Color::rgb8(0x6A, 0x99, 0x55)));
        assert_ne!(colour(&whole[1], 0), colour(&whole[0], 0));
        assert!(whole.iter().all(|l| l.runs.iter().all(|r| r.range.end <= l.text.len())));
        // Written a piece at a time, it is coloured the same, and the lines before the last are the lines given
        // before: nothing draws them again.
        let mut grown = Snippet::new("rust");
        let mut before = Vec::new();
        for end in 1..=text.len() {
            let now = grown.lines(&text[..end], &theme);
            for (old, new) in before.iter().zip(&now).take(now.len().saturating_sub(2)) {
                assert!(Rc::ptr_eq(old, new));
            }
            before = now;
        }
        let same = |a: &[Rc<Line>], b: &[Rc<Line>]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.text == b.text && a.runs == b.runs)
        };
        assert!(same(&before, &whole));
        // A language not known is drawn plain, a line at a time all the same; another theme colours all again.
        let plain = Snippet::new("").lines(text, &theme);
        assert!(plain.len() == 5 && plain.iter().all(|l| l.runs.is_empty()));
        let other = Rc::new((*theme).clone());
        let again = grown.lines(text, &other);
        assert!(again.iter().zip(&before).all(|(a, b)| a.id != b.id));
    }

    #[test]
    fn the_themes_token_colours_colour_the_scopes_as_vs_code_does() {
        let all = ca_themes::built_in();
        let theme = theme_of(&ca_themes::chosen(&all, "dark-modern", true).json);
        let h = Highlighter::new(&theme);
        let scope = |s: &str| ScopeStack::from_str(s).expect("scope");
        let comment = h.style_for_stack(scope("source.rust comment.line.double-slash.rust").as_slice());
        let keyword = h.style_for_stack(scope("source.rust keyword.control.rust").as_slice());
        assert_ne!(comment.foreground, keyword.foreground);
        // Dark Modern's comments are green, #6A9955.
        assert_eq!((comment.foreground.r, comment.foreground.g, comment.foreground.b), (0x6A, 0x99, 0x55));
        // A macro (println!) is coloured as a function is, #DCDCAA.
        let mac = h.style_for_stack(scope("source.rust support.macro.rust").as_slice());
        assert_eq!((mac.foreground.r, mac.foreground.g, mac.foreground.b), (0xDC, 0xDC, 0xAA));
    }

    /// A line's runs and their colours.
    type Spans = Vec<(std::ops::Range<usize>, u32)>;

    /// A file's lines as its grammar colours them under Dark Modern (every line parses): the colour of a piece of a
    /// line, by its first place in it.
    fn coloured(path: &str, text: &str) -> impl Fn(usize, &str) -> u32 {
        let all = ca_themes::built_in();
        let theme = theme_of(&ca_themes::chosen(&all, "dark-modern", true).json);
        let syntax = syntax_for(path, text.lines().next().unwrap_or("")).unwrap_or_else(|| panic!("{path}"));
        let mut lines = syntect::easy::HighlightLines::new(syntax, &theme);
        let mut out: Vec<(String, Spans)> = Vec::new();
        for line in text.split_inclusive('\n') {
            let runs = lines.highlight_line(line, &SYNTAXES).unwrap_or_else(|e| panic!("{path}: {line}: {e}"));
            let mut at = 0;
            let mut spans = Vec::new();
            for (style, piece) in runs {
                let c = style.foreground;
                spans.push((at..at + piece.len(), u32::from_be_bytes([0, c.r, c.g, c.b])));
                at += piece.len();
            }
            out.push((line.to_string(), spans));
        }
        let path = path.to_string();
        move |line, needle| {
            let (text, spans) = &out[line];
            let at = text.find(needle).unwrap_or_else(|| panic!("{path}:{line} has no {needle}"));
            spans.iter().find(|(r, _)| r.contains(&at)).map(|(_, c)| *c).expect("coloured")
        }
    }

    // Dark Modern's colours, as VS Code's.
    const COMMENT: u32 = 0x6A9955;
    const STRING: u32 = 0xCE9178;
    const REGEXP: u32 = 0xD16969;
    const NUMBER: u32 = 0xB5CEA8;
    const STORAGE: u32 = 0x569CD6;
    const CONTROL: u32 = 0xC586C0;
    const TYPE: u32 = 0x4EC9B0;
    const FUNCTION: u32 = 0xDCDCAA;
    const VARIABLE: u32 = 0x9CDCFE;
    const CONSTANT: u32 = 0x4FC1FF;

    #[test]
    fn the_windows_own_grammars_load_and_link() {
        for (name, text) in GRAMMARS {
            let grammar = SyntaxDefinition::load_from_str(text, true, None);
            assert!(grammar.as_ref().is_ok_and(|g| g.name == *name), "{name}: {:?}", grammar.err());
            assert!(SYNTAXES.find_syntax_by_name(name).is_some(), "{name}");
        }
        // What they include (TypeScript's code, HTML, CSS) is found.
        let theirs = SyntaxSet::load_defaults_newlines().find_unlinked_contexts();
        let unlinked: Vec<String> = SYNTAXES.find_unlinked_contexts().difference(&theirs).cloned().collect();
        assert!(unlinked.is_empty(), "{unlinked:?}");
        for (path, name) in [
            ("src/a.ts", "TypeScript"),
            ("a.mts", "TypeScript"),
            ("App.tsx", "TypeScript JSX"),
            ("App.jsx", "JavaScript JSX"),
            ("Cargo.toml", "TOML"),
            ("Dockerfile", "Dockerfile"),
            ("app.dockerfile", "Dockerfile"),
            ("a.kts", "Kotlin"),
            ("a.psm1", "PowerShell"),
            ("main.tf", "Terraform"),
            ("a.hcl", "Terraform"),
            ("schema.gql", "GraphQL"),
            ("App.vue", "Vue"),
            ("App.svelte", "Svelte"),
        ] {
            assert_eq!(syntax_for(path, "").map(|s| s.name.as_str()), Some(name), "{path}");
        }
        assert_eq!(syntax_for("run", "#!/usr/bin/env -S deno run").map(|s| s.name.as_str()), Some("TypeScript"));
        assert_eq!(syntax_for("run", "#!/usr/bin/env pwsh").map(|s| s.name.as_str()), Some("PowerShell"));
    }

    #[test]
    fn typescript_is_coloured_as_vs_code_colours_it() {
        let c = coloured(
            "a.ts",
            concat!(
                "// note\n",
                "import { a } from \"./b\";\n",
                "/** Doc @param x */\n",
                "export interface Shape { area(): number }\n",
                "const re = /a[/]b/g, t = `x ${ {k: 1}.k } y`;\n",
                "class Box<T> extends Base implements Shape {\n",
                "  private size: number = 0x1F;\n",
                "  area(): number { return this.size * 2; }\n",
                "}\n",
                "type Id = string | number;\n",
                "const go = async (x: Id) => x;\n",
                "export default function make(): Box<string> { return new Box(); }\n",
            ),
        );
        assert_eq!(c(0, "note"), COMMENT);
        assert_eq!(c(1, "import"), CONTROL);
        assert_eq!(c(1, "./b"), STRING);
        assert_eq!(c(2, "Doc"), COMMENT);
        assert_eq!(c(3, "interface"), STORAGE);
        assert_eq!(c(3, "Shape"), TYPE);
        assert_eq!(c(4, "a[/]b"), REGEXP);
        assert_eq!(c(4, "1}"), NUMBER);
        // The template goes on after its `${…}`, an object in it and all.
        assert_eq!(c(4, " y`"), STRING);
        assert_eq!(c(5, "class"), STORAGE);
        assert_eq!(c(5, "Box"), TYPE);
        assert_eq!(c(5, "Base"), TYPE);
        assert_eq!(c(6, "0x1F"), NUMBER);
        assert_eq!(c(6, "number"), TYPE);
        assert_eq!(c(7, "area"), FUNCTION);
        assert_eq!(c(7, "return"), CONTROL);
        assert_eq!(c(9, "Id"), TYPE);
        assert_eq!(c(10, "go"), FUNCTION);
        assert_eq!(c(10, "=>"), STORAGE);
        assert_eq!(c(11, "function"), STORAGE);
        assert_eq!(c(11, "make"), FUNCTION);
        assert_eq!(c(11, "return"), CONTROL);
    }

    #[test]
    fn jsx_tags_are_coloured_among_the_code() {
        let c = coloured(
            "a.tsx",
            concat!(
                "const el = <div className=\"a\" onClick={() => go({x: 1})}>\n",
                "  Hi &amp; {name} <br/>\n",
                "  <Item />\n",
                "</div>;\n",
                "const n = a < b ? 1 : 2;\n",
                "export function App() { return null; }\n",
                "const id = <T extends object>(x: T) => x;\n",
                "export const k = 1;\n",
            ),
        );
        assert_eq!(c(0, "div"), STORAGE);
        assert_eq!(c(0, "className"), VARIABLE);
        assert_eq!(c(0, "\"a\""), STRING);
        assert_eq!(c(0, "go"), FUNCTION);
        assert_eq!(c(2, "Item"), STORAGE);
        assert_eq!(c(4, "const"), STORAGE);
        assert_eq!(c(4, "1"), NUMBER);
        assert_eq!(c(5, "function"), STORAGE);
        assert_eq!(c(5, "App"), FUNCTION);
        // A generic function's parameters are no tag.
        assert_eq!(c(6, "object"), TYPE);
        assert_eq!(c(7, "export"), CONTROL);
        let c = coloured("a.jsx", "const a = <A b=\"c\" />;\nexport default a;\n");
        assert_eq!(c(0, "A "), STORAGE);
        assert_eq!(c(1, "export"), CONTROL);
    }

    #[test]
    fn toml_and_dockerfiles_are_coloured() {
        let c = coloured(
            "Cargo.toml",
            concat!(
                "# c\n[package]\nname = \"ca\" # x\nversion = 1_000\n[[bin]]\ninline = { a = true, b = [1, 2] }\n",
                "text = \"\"\"\nmany\n\"\"\"\nlast = 'lit'\n",
            ),
        );
        assert_eq!(c(0, "c"), COMMENT);
        assert_eq!(c(1, "package"), VARIABLE);
        assert_eq!(c(2, "ca"), STRING);
        assert_eq!(c(2, "x"), COMMENT);
        assert_eq!(c(3, "1_000"), NUMBER);
        assert_eq!(c(5, "true"), STORAGE);
        assert_eq!(c(5, "2"), NUMBER);
        assert_eq!(c(7, "many"), STRING);
        assert_eq!(c(9, "last"), VARIABLE);
        assert_eq!(c(9, "lit"), STRING);
        let c = coloured(
            "Dockerfile",
            concat!(
                "# syntax=docker/dockerfile:1\nFROM rust:1 AS build\nRUN cargo build --release && \\\n",
                "    echo \"done $MODE\"\nCOPY --from=build /a /b\nCMD [\"/b\"]\n",
            ),
        );
        assert_eq!(c(1, "FROM"), STORAGE);
        assert_eq!(c(1, "AS"), CONTROL);
        assert_eq!(c(2, "release"), VARIABLE);
        assert_eq!(c(3, "done"), STRING);
        assert_eq!(c(4, "COPY"), STORAGE);
        assert_eq!(c(4, "from"), VARIABLE);
        assert_eq!(c(5, "/b"), STRING);
        // As a fenced block in an answer draws it: each instruction its own.
        let all = ca_themes::built_in();
        let theme = Rc::new(theme_of(&ca_themes::chosen(&all, "dark-modern", true).json));
        let lines = Snippet::new("docker").lines("FROM a\nRUN b\nCOPY c d", &theme);
        let at = |l: &Line| l.runs.iter().find(|r| r.range.contains(&0)).map(|r| r.colour);
        assert!(lines.iter().all(|l| at(l) == Some(Color::rgb8(0x56, 0x9C, 0xD6))), "{lines:?}");
    }

    #[test]
    fn kotlin_powershell_terraform_and_graphql_are_coloured() {
        let c = coloured(
            "a.kt",
            concat!(
                "package app.core\n/* a /* nested */ still */\ndata class User(val name: String)\n",
                "fun String.shout(): String = \"${this.uppercase()}!\"\n",
                "fun main() { if (true) println(\"hi $x\") }\n",
                "fun size(): Int {\n",
                "class A : Base { init { run { } } }\n",
            ),
        );
        assert_eq!(c(1, "still"), COMMENT);
        assert_eq!(c(2, "class"), STORAGE);
        assert_eq!(c(2, "User"), TYPE);
        assert_eq!(c(3, "shout"), FUNCTION);
        assert_eq!(c(3, "!"), STRING);
        assert_eq!(c(4, "if"), CONTROL);
        assert_eq!(c(4, "main"), FUNCTION);
        assert_eq!(c(4, "hi"), STRING);
        // A type before a `{` is a type, a lower-case name a call with a lambda.
        assert_eq!(c(5, "Int"), TYPE);
        assert_eq!(c(6, "Base"), TYPE);
        assert_eq!(c(6, "run"), FUNCTION);
        let c = coloured(
            "a.ps1",
            concat!(
                "<# .SYNOPSIS\n  Help #>\nfunction Get-Thing { param([string]$Name) }\n",
                "$x = \"a $($Name.Length) b\"\nif ($x) { Write-Host 'yes' }\n",
            ),
        );
        assert_eq!(c(1, "Help"), COMMENT);
        assert_eq!(c(2, "function"), STORAGE);
        assert_eq!(c(2, "Get-Thing"), FUNCTION);
        assert_eq!(c(2, "$Name"), VARIABLE);
        assert_eq!(c(3, " b"), STRING);
        assert_eq!(c(4, "if"), CONTROL);
        assert_eq!(c(4, "Write-Host"), FUNCTION);
        assert_eq!(c(4, "yes"), STRING);
        let c = coloured(
            "main.tf",
            concat!(
                "# c\nresource \"aws_s3_bucket\" \"logs\" {\n  bucket = \"x-${var.env}\"\n  count  = 2\n}\n",
                "output \"o\" {\n  value = <<EOT\nhi ${local.a}\nEOT\n}\nlocals { on = true }\n",
            ),
        );
        assert_eq!(c(0, "c"), COMMENT);
        assert_eq!(c(1, "resource"), STORAGE);
        assert_eq!(c(1, "logs"), STRING);
        assert_eq!(c(2, "bucket"), VARIABLE);
        assert_eq!(c(2, "x-"), STRING);
        assert_eq!(c(3, "2"), NUMBER);
        assert_eq!(c(7, "hi"), STRING);
        assert_eq!(c(10, "locals"), STORAGE);
        assert_eq!(c(10, "true"), STORAGE);
        let c = coloured(
            "a.graphql",
            concat!(
                "# c\nquery Get($id: ID!) { user(id: $id) { ...F @include(if: true) } }\n",
                "fragment F on User { name }\n\"\"\"Doc\"\"\"\ntype User implements Node { id: ID! name: String }\n",
            ),
        );
        assert_eq!(c(0, "c"), COMMENT);
        assert_eq!(c(1, "query"), STORAGE);
        assert_eq!(c(1, "Get"), FUNCTION);
        assert_eq!(c(1, "ID"), TYPE);
        assert_eq!(c(1, "$id"), VARIABLE);
        assert_eq!(c(2, "F"), FUNCTION);
        assert_eq!(c(3, "Doc"), STRING);
        assert_eq!(c(4, "User"), TYPE);
        assert_eq!(c(4, "String"), TYPE);
    }

    #[test]
    fn vue_and_svelte_colour_their_template_script_and_style() {
        let c = coloured(
            "App.vue",
            concat!(
                "<template>\n  <p class=\"a\">{{ count + 1 }}</p>\n</template>\n<script lang=\"ts\">\n",
                "const count: number = 1;\n</script>\n<style>\np { color: red; }\n</style>\n<div>end</div>\n",
            ),
        );
        assert_eq!(c(1, "p "), STORAGE);
        assert_eq!(c(1, "class"), VARIABLE);
        assert_eq!(c(1, "1"), NUMBER);
        assert_eq!(c(4, "const"), STORAGE);
        assert_eq!(c(4, "count"), CONSTANT);
        assert_eq!(c(4, "number"), TYPE);
        assert_eq!(c(7, "color"), VARIABLE);
        assert_eq!(c(9, "div"), STORAGE);
        let c = coloured(
            "App.svelte",
            concat!(
                "<script lang=\"ts\">\n  let n = 0;\n</script>\n{#if n > 1}\n  <b>{n}</b>\n{:else}\n  <i>none</i>\n",
                "{/if}\n<style>b { color: red; }</style>\n",
            ),
        );
        assert_eq!(c(1, "let"), STORAGE);
        assert_eq!(c(3, "if"), CONTROL);
        assert_eq!(c(3, "1"), NUMBER);
        assert_eq!(c(4, "b"), STORAGE);
        assert_eq!(c(5, "else"), CONTROL);
        assert_eq!(c(7, "if"), CONTROL);
        assert_eq!(c(8, "color"), VARIABLE);
    }

    impl Colours {
        /// A line coloured, as the editor does when it lays it out.
        fn shown(&self, line: usize) {
            let _ = self.runs(line);
        }

        fn parsed(&self) -> u64 {
            self.parsed_lines.get()
        }
    }

    /// A Rust file of `n` lines: functions with doc comments, strings and numbers.
    fn rust_file(n: usize) -> String {
        let mut out = String::new();
        for i in 0..n {
            let line = match i % 6 {
                0 => "/// Adds two numbers.".to_string(),
                1 => format!("fn add_{i}(a: u32, b: u32) -> u32 {{"),
                2 => format!("    let s = \"text {i}\"; // a comment"),
                3 => format!("    a + b * {i}"),
                4 => "}".to_string(),
                _ => String::new(),
            };
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    const SCREEN: usize = 60;

    /// A file opened in a tab (as the window opens one, its edits followed), its colours of the window's theme.
    fn opened(ui: crate::state::Ui, path: &str, text: &str) -> Rc<Colours> {
        let send: crate::state::Send = Rc::new(|_| {});
        ui.take(&serde_json::json!({"type": "file", "path": path, "text": text, "modified": 1}), &send);
        let colours = ui.tab(path).expect("open").colours.clone();
        colours.set_theme(theme_of(&ui.theme_json()));
        colours
    }

    /// Each line's runs as a parse of the whole text from its start finds them.
    fn truth(ui: crate::state::Ui, path: &str, text: &str) -> Vec<LineRuns> {
        let scope = floem::reactive::Scope::new();
        let colours = Colours::new(Rc::new(TextDocument::new(scope, text)), path);
        colours.set_theme(theme_of(&ui.theme_json()));
        (0..text.split('\n').count()).map(|l| colours.runs(l).0).collect()
    }

    /// The person's case: a 100,000-line file opened, scrolled to its end, typed in, and its tab left and come
    /// back to. Each step colours a screen of lines and parses about a screen of lines, not the file; the rest is
    /// parsed a slice at a time, and the lines drawn are laid out again only if they come out otherwise.
    #[test]
    fn a_long_file_is_coloured_a_screen_at_a_time_and_its_parse_is_kept_by_its_tab() {
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        // (A tenth of it unoptimised: the counts are the same for any length.)
        let lines = if cfg!(debug_assertions) { 10_000 } else { 100_000 };
        let ui = crate::state::Ui::new();
        let path = "stress/big.rs";
        let colours = opened(ui, path, &rust_file(lines));
        let tab_doc = ui.tab(path).expect("open").doc;
        let rev = tab_doc.cache_rev();
        let theme = || theme_of(&ui.theme_json());
        let screen = |top: usize| (top..top + SCREEN).for_each(|l| colours.shown(l));
        let step = |name: &str, f: &dyn Fn()| {
            let (before, at) = (colours.parsed(), Instant::now());
            f();
            let n = colours.parsed() - before;
            println!("{name}: {n} lines parsed in {:?}", at.elapsed());
            n
        };
        let end = lines - SCREEN;
        let opened = step("opened", &|| screen(0));
        let scrolled = step("scrolled to the end", &|| screen(end));
        // The rest, a slice at a time (a slice of no time parses one chunk).
        let (redrawn, at) = (rev.get_untracked(), Instant::now());
        let (mut slices, mut most) = (0, 0);
        loop {
            let before = colours.parsed();
            let more = colours.catch_up(Duration::ZERO);
            most = most.max(colours.parsed() - before);
            slices += 1;
            if !more {
                break;
            }
        }
        let redraws = rev.get_untracked() - redrawn;
        println!("caught up in {slices} slices of at most {most} lines, {redraws} relayouts, in {:?}", at.elapsed());
        let typed = step("typed at the end", &|| {
            let at = tab_doc.rope_text().offset_of_line(end + 30);
            tab_doc.edit_single(Selection::caret(at), "x", EditType::InsertChars);
            screen(end);
        });
        let back = step("switched away and back", &|| {
            colours.set_theme(theme());
            screen(end);
        });
        let again = step("laid out again", &|| screen(end));
        // As in the window: the editor lays its screen out as soon as the text changes, before the document tells
        // of the edit (the edit then found by comparing the texts).
        let laying = Rc::new(Cell::new(false));
        {
            let (laying, colours) = (laying.clone(), colours.clone());
            ui.scope.create_effect(move |_| {
                floem::reactive::SignalTrack::track(&rev);
                if laying.get() {
                    (end..end + SCREEN).for_each(|l| colours.shown(l));
                }
            });
        }
        laying.set(true);
        let laid = step("typed at the end, laid out at once", &|| {
            let at = tab_doc.rope_text().offset_of_line(end + 31);
            tab_doc.edit_single(Selection::caret(at), "y", EditType::InsertChars);
        });
        laying.set(false);
        // Another file of the same language: its grammar is loaded already.
        let other = self::opened(ui, "stress/other.rs", &rust_file(SCREEN * 2));
        let (before, at) = (other.parsed(), Instant::now());
        (0..SCREEN).for_each(|l| other.shown(l));
        println!("another file opened: {} lines parsed in {:?}", other.parsed() - before, at.elapsed());
        assert!(laid <= 2, "typed, laid out at once: {laid}");
        assert!(opened <= 2 * SCREEN as u64, "opened: {opened}");
        assert!(scrolled <= (LEAD + SCREEN) as u64, "scrolled to the end: {scrolled}");
        assert!(most <= CHUNK as u64, "a slice: {most}");
        assert!(slices >= (lines - AHEAD) / CHUNK, "the parse reached the end a slice at a time: {slices}");
        assert!(redraws <= 1, "the guess was about right: laid out again at most once ({redraws})");
        assert_eq!(colours.timers.get(), 1, "one slice's timer waits at a time");
        assert!(typed <= 2, "typed: {typed}");
        assert_eq!(back, 0, "switched away and back");
        assert_eq!(again, 0, "laid out again");
    }

    /// Edits of each kind: the parse goes on from the edit until a line ends as it did, and every line then has
    /// the runs a parse of the whole new text gives it.
    #[test]
    fn an_edit_is_parsed_until_a_line_ends_as_before_and_every_line_is_coloured_as_a_whole_parse_does() {
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::{SelRegion, Selection};
        const LINES: usize = 2_000;
        let ui = crate::state::Ui::new();
        let path = "edits/a.rs";
        let colours = opened(ui, path, &rust_file(LINES));
        let doc = ui.tab(path).expect("open").doc;
        (0..LINES).for_each(|l| colours.shown(l));
        let offset = |line: usize, col: usize| doc.rope_text().offset_of_line(line) + col;
        let edits: Vec<(&str, Selection, &str, u64)> = vec![
            ("a character typed", Selection::caret(offset(10, 0)), "x", 2),
            ("a line broken", Selection::caret(offset(20, 3)), "\n", 3),
            ("a line taken away", Selection::region(offset(30, 0), offset(31, 0)), "", 2),
            (
                "two carets typed",
                {
                    let mut s = Selection::new();
                    s.add_region(SelRegion::caret(offset(40, 0)));
                    s.add_region(SelRegion::caret(offset(50, 0)));
                    s
                },
                "y",
                12,
            ),
            ("a comment opened", Selection::caret(offset(60, 0)), "/*", u64::MAX),
            ("the comment closed", Selection::caret(offset(70, 0)), "*/", u64::MAX),
        ];
        for (name, at, text, most) in edits {
            doc.edit_single(at, text, EditType::InsertChars);
            let before = colours.parsed();
            let now = doc.rope_text().text().to_string();
            let count = now.lines().count();
            let got: Vec<_> = (0..count).map(|l| colours.runs(l)).collect();
            let parsed = colours.parsed() - before;
            println!("{name}: {parsed} lines parsed");
            assert!(parsed <= most, "{name}: {parsed} lines parsed");
            let want = truth(ui, path, &now);
            for (l, (runs, sure)) in got.iter().enumerate() {
                assert!(sure, "{name}: line {l} sure");
                assert!(**runs == *want[l], "{name}: line {l} as a whole parse colours it");
            }
        }
    }

    /// A line drawn far past the parse is guessed at once, and laid out again when the parse comes to it otherwise.
    #[test]
    fn a_line_far_past_the_parse_is_guessed_and_laid_out_again_when_the_guess_was_wrong() {
        const LINES: usize = 2_000;
        let ui = crate::state::Ui::new();
        let path = "far/a.rs";
        // All of it in a comment, which a guess from a line without indentation does not know.
        let text = format!("/*\n{}*/\n", rust_file(LINES));
        let colours = opened(ui, path, &text);
        let rev = ui.tab(path).expect("open").doc.cache_rev();
        let line = 1_502;
        let before = colours.parsed();
        let (guessed, sure) = colours.runs(line);
        assert!(!sure);
        assert!(colours.parsed() - before <= LEAD as u64 + 1, "guessed from a little above");
        let want = truth(ui, path, &text);
        assert!(*guessed != *want[line], "a guess outside the comment");
        let at = rev.get_untracked();
        while colours.catch_up(Duration::ZERO) {}
        assert_eq!(rev.get_untracked(), at + 1, "laid out again once");
        let (runs, sure) = colours.runs(line);
        assert!(sure && *runs == *want[line]);
    }

    /// A comment opened with a screen of lines drawn, then the line typed in again before the parse went past the
    /// screen: the lines below the screen, parsed before the comment, are not taken as they were.
    #[test]
    fn an_edit_before_the_last_ones_parse_ended_does_not_keep_the_lines_parsed_before_it() {
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        const LINES: usize = 2_000;
        let ui = crate::state::Ui::new();
        let path = "twice/a.rs";
        let colours = opened(ui, path, &rust_file(LINES));
        let doc = ui.tab(path).expect("open").doc;
        (0..LINES).for_each(|l| colours.shown(l));
        let at = |line: usize, col: usize| doc.rope_text().offset_of_line(line) + col;
        doc.edit_single(Selection::caret(at(10, 0)), "/*", EditType::InsertChars);
        (0..SCREEN).for_each(|l| colours.shown(l));
        doc.edit_single(Selection::caret(at(10, 2)), "a", EditType::InsertChars);
        (0..SCREEN).for_each(|l| colours.shown(l));
        let now = doc.rope_text().text().to_string();
        let want = truth(ui, path, &now);
        for (l, want) in want.iter().enumerate() {
            let (runs, sure) = colours.runs(l);
            assert!(sure, "line {l} sure");
            assert!(*runs == **want, "line {l} as a whole parse colours it");
        }
    }

    /// The editor lays out the lines on screen as soon as the text changes, before the document tells of the edit:
    /// those lines get the runs of their text as it is then, a line broken or typed in alike, and the edit told
    /// after is not taken twice.
    #[test]
    fn lines_laid_out_before_the_document_tells_of_the_edit_are_coloured_as_their_text_is() {
        use floem::reactive::SignalTrack;
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        const LINES: usize = 200;
        let ui = crate::state::Ui::new();
        let path = "early/a.rs";
        let colours = opened(ui, path, &rust_file(LINES));
        let doc = ui.tab(path).expect("open").doc;
        let rev = doc.cache_rev();
        // What the editor's screen got at each layout (as Floem's screen lines follow the text's revision).
        let laid: Rc<RefCell<Vec<LineRuns>>> = Rc::default();
        {
            let (colours, laid) = (colours.clone(), laid.clone());
            ui.scope.create_effect(move |_| {
                rev.track();
                *laid.borrow_mut() = (0..SCREEN).map(|l| colours.runs(l).0).collect();
            });
        }
        let at = |line: usize, col: usize| doc.rope_text().offset_of_line(line) + col;
        let edits: Vec<(&str, usize, usize, &str)> =
            vec![("a line broken", 8, 3, "\n"), ("a comment opened", 13, 0, "/*"), ("a character typed", 20, 4, "x")];
        for (name, line, col, text) in edits {
            doc.edit_single(Selection::caret(at(line, col)), text, EditType::InsertChars);
            let now = doc.rope_text().text().to_string();
            let want = truth(ui, path, &now);
            for (l, runs) in laid.borrow().iter().enumerate() {
                assert!(**runs == *want[l], "{name}: line {l} laid out with the runs of its text");
            }
            for (l, want) in want.iter().enumerate() {
                assert!(*colours.runs(l).0 == **want, "{name}: line {l} after the document told of it");
            }
        }
    }

    /// Edits, screens drawn and slices of the parse in a mixed order (the same each run): every line drawn as sure
    /// is coloured as a parse of the whole text colours it, and once the parse is done every line is.
    #[test]
    fn edits_screens_and_slices_in_any_order_colour_every_line_as_a_whole_parse_does() {
        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        let ui = crate::state::Ui::new();
        let path = "mixed/a.rs";
        let colours = opened(ui, path, &rust_file(1_500));
        let doc = ui.tab(path).expect("open").doc;
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % below.max(1)
        };
        let (mut drawn, mut slices) = (0, 0);
        for step in 0..400 {
            let text = doc.rope_text();
            let (len, lines) = (text.len(), text.last_line() + 1);
            let at = next(len);
            let edit = |sel: Selection, what: &str| doc.edit_single(sel, what, EditType::InsertChars);
            match next(9) {
                0 => edit(Selection::caret(at), "q"),
                1 if len > 1 => edit(Selection::region(at.min(len - 1), at.min(len - 1) + 1), ""),
                2 => edit(Selection::caret(at), "\n"),
                3 if lines > 2 => {
                    let end = text.offset_of_line(next(lines - 1) + 1) - 1;
                    edit(Selection::region(end, end + 1), "");
                }
                4 => edit(Selection::caret(text.offset_of_line(next(lines))), "/*"),
                5 => edit(Selection::caret(text.offset_of_line(next(lines))), "*/"),
                6 => {
                    let top = next(lines);
                    let screen: Vec<_> = (top..(top + SCREEN).min(lines)).map(|l| (l, colours.runs(l))).collect();
                    let want = truth(ui, path, &doc.rope_text().text().to_string());
                    for (l, (runs, sure)) in screen {
                        assert!(
                            !sure || *runs == *want[l],
                            "step {step}: line {l} drawn sure as a whole parse colours it"
                        );
                    }
                    drawn += 1;
                }
                // The whole file drawn (scrolled through), so the parse is past what is edited next.
                8 => (0..lines).for_each(|l| colours.shown(l)),
                _ => {
                    for _ in 0..next(4) + 1 {
                        colours.catch_up(Duration::ZERO);
                    }
                    slices += 1;
                }
            }
        }
        while colours.catch_up(Duration::ZERO) {}
        let now = doc.rope_text().text().to_string();
        let want = truth(ui, path, &now);
        for (l, want) in want.iter().enumerate() {
            let (runs, sure) = colours.runs(l);
            assert!(sure && *runs == **want, "line {l} at the end as a whole parse colours it");
        }
        assert!(drawn > 20 && slices > 20, "{drawn} screens, {slices} slices");
    }
}
