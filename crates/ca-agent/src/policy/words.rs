//! A command line's words, comments and here-documents as sh reads them, for the scanner of the rules.

use super::{closing, closing_brace, closing_tick, is_name};

/// Where `$'…'` opened at `start` closes, past escaped quotes.
pub(super) fn closing_ansi(chars: &[char], start: usize) -> usize {
    let mut i = start;
    while i < chars.len() && chars[i] != '\'' {
        i += 1 + usize::from(chars[i] == '\\');
    }
    i.min(chars.len())
}

/// The line break that ends the line `at` is on, or the end.
pub(super) fn line_end(chars: &[char], at: usize) -> usize {
    chars[at..].iter().position(|c| *c == '\n').map_or(chars.len(), |n| at + n)
}

/// What a backtick's text runs: one level of its escapes gone, so that a pair inside it is one.
pub(super) fn unescaped_ticks(chars: &[char]) -> String {
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && matches!(chars.get(i + 1), Some('`' | '\\' | '$')) {
            i += 1;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// A here-document as its line opens it: `<<EOF`, `<<-'EOF'`.
#[derive(Debug)]
pub(super) struct Heredoc {
    ends: Vec<char>,
    /// `<<-`: tabs before its last line are not part of it.
    tabs: bool,
    /// Its text is taken as it is, so nothing runs inside it.
    pub(super) quoted: bool,
    /// The index after the word that names its end.
    pub(super) stop: usize,
}

/// The here-document that `<<` at `at` opens; none for `<<<` or with no word after it.
pub(super) fn heredoc(chars: &[char], at: usize) -> Option<Heredoc> {
    let mut i = at + 2;
    let tabs = chars.get(i) == Some(&'-');
    i += usize::from(tabs);
    while matches!(chars.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    let (mut ends, mut quoted, mut quote) = (Vec::new(), false, None::<char>);
    while let Some(&c) = chars.get(i) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) if c == '\n' => return None,
            Some('"') if c == '\\' && matches!(chars.get(i + 1), Some('"' | '\\' | '$' | '`')) => {
                i += 1;
                ends.push(chars[i]);
            }
            // Written in a way not followed here, so its end is not known: its lines are read as commands.
            None if c == '$' && matches!(chars.get(i + 1), Some('\'' | '"')) => return None,
            Some(_) => ends.push(c),
            None if c == '\'' || c == '"' => (quote, quoted) = (Some(c), true),
            None if c == '\\' => quoted = true,
            None if c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')') => break,
            None => ends.push(c),
        }
        i += 1;
    }
    (quoted || !ends.is_empty()).then_some(Heredoc { ends, tabs, quoted, stop: i })
}

/// Where the text of a here-document that begins at `start` ends, and where the line after it begins.
pub(super) fn heredoc_end(chars: &[char], start: usize, h: &Heredoc) -> Option<(usize, usize)> {
    let mut at = start;
    while at < chars.len() {
        let end = line_end(chars, at);
        let mut line = &chars[at..end];
        while h.tabs && line.first() == Some(&'\t') {
            line = &line[1..];
        }
        if line.strip_suffix(&['\r']).unwrap_or(line) == h.ends {
            return Some((at, (end + 1).min(chars.len())));
        }
        at = end + 1;
    }
    None
}

/// What runs inside a here-document's text: its `$(…)` and backticks, quotes meaning nothing there.
pub(super) fn substitutions(chars: &[char]) -> Vec<String> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < chars.len() {
        let (start, end) = match (chars[i], chars.get(i + 1)) {
            ('\\', _) => {
                i += 2;
                continue;
            }
            ('$', Some('(')) => (i + 2, closing(chars, i + 2, '(', ')')),
            ('`', _) => (i + 1, closing_tick(chars, i + 1)),
            _ => {
                i += 1;
                continue;
            }
        };
        out.push(chars[start.min(end)..end].iter().collect());
        i = end + 1;
    }
    out
}

/// A word of a part, as the shell passes it on, with where it stands in the part.
#[derive(Debug, Default)]
pub(super) struct Word {
    pub(super) text: String,
    pub(super) start: usize,
    pub(super) end: usize,
    /// Written with a quote or an escape, so it is no word of the shell's own (`"if"`).
    pub(super) quoted: bool,
    /// An unquoted parenthesis ([`shell_words`] only).
    pub(super) mark: bool,
}

/// A part's words as the shell passes them on: split at blanks outside quotes, with the quotes and escapes gone. A
/// `$(…)`, a backtick's or a `${…}` stays in its word as it is written, blanks and all.
pub(super) fn words(part: &str) -> Vec<String> {
    read_words(part, false).0.into_iter().map(|w| w.text).collect()
}

/// As [`words`], as a shell parts them where a command may begin: unquoted parentheses are words of their own, and
/// redirects are left out with their targets. With the texts given as `<<<`.
pub(super) fn shell_words(part: &str) -> (Vec<Word>, Vec<String>) {
    read_words(part, true)
}

fn read_words(part: &str, shell: bool) -> (Vec<Word>, Vec<String>) {
    /// What the next word is: a word, a redirect's target, or the text of `<<<`.
    #[derive(Clone, Copy, PartialEq)]
    enum Next {
        Word,
        Target,
        Text,
    }
    let (places, chars): (Vec<usize>, Vec<char>) = part.char_indices().unzip();
    let place = |i: usize| places.get(i).copied().unwrap_or(part.len());
    let (mut out, mut texts) = (Vec::new(), Vec::new());
    let (mut cur, mut quote, mut coming) = (None::<Word>, None::<char>, Next::Word);
    // A pair that never closes is what it is written as; no other of its kind is looked for after it.
    let mut unclosed = [false; 3];
    let mut i = 0;
    let mut end_word = |cur: &mut Option<Word>, coming: &mut Next, at: usize| {
        if let Some(mut w) = cur.take() {
            w.end = place(at);
            match std::mem::replace(coming, Next::Word) {
                Next::Word => out.push(w),
                Next::Target => {}
                Next::Text => texts.push(w.text),
            }
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let begin = || Word { start: place(i), ..Word::default() };
        // A line break after a backslash is nothing, also inside double quotes.
        if c == '\\' && quote != Some('\'') && matches!(next, Some('\n' | '\r')) {
            let ends = if next == Some('\r') && chars.get(i + 2) == Some(&'\n') { 3 } else { 2 };
            i += ends;
            continue;
        }
        let pair = match c {
            _ if quote == Some('\'') => None,
            '$' if next == Some('(') => Some((0, 2)),
            '<' | '>' if next == Some('(') && quote.is_none() => Some((0, 2)),
            '$' if next == Some('{') => Some((1, 2)),
            '`' => Some((2, 1)),
            _ => None,
        };
        if let Some((kind, skip)) = pair
            && !unclosed[kind]
        {
            let end = match kind {
                0 => closing(&chars, i + skip, '(', ')'),
                1 => closing_brace(&chars, i + skip, quote == Some('"')),
                _ => closing_tick(&chars, i + skip),
            };
            if end < chars.len() {
                cur.get_or_insert_with(begin).text.extend(&chars[i..=end]);
                i = end + 1;
                continue;
            }
            unclosed[kind] = true;
        }
        match quote {
            Some(q) if c == q => quote = None,
            // Inside double quotes a backslash escapes only these, and is itself before anything else.
            Some('"') if c == '\\' && matches!(next, Some('"' | '\\' | '$' | '`')) => {
                cur.get_or_insert_with(begin).text.extend(next);
                i += 1;
            }
            Some(_) => cur.get_or_insert_with(begin).text.push(c),
            None if c == '$' && next == Some('\'') => {
                let end = closing_ansi(&chars, i + 2);
                let w = cur.get_or_insert_with(begin);
                w.quoted = true;
                ansi(&chars[(i + 2).min(end)..end], &mut w.text);
                i = end;
            }
            // Bash's `$"…"` is a quoted text.
            None if c == '$' && next == Some('"') => {}
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                cur.get_or_insert_with(begin).quoted = true;
            }
            None if c == '\\' => {
                let w = cur.get_or_insert_with(begin);
                w.quoted = true;
                w.text.extend(next);
                i += 1;
            }
            None if c.is_whitespace() => end_word(&mut cur, &mut coming, i),
            None if shell && (c == '(' || c == ')') => {
                end_word(&mut cur, &mut coming, i);
                coming = Next::Word;
                cur = Some(Word { text: c.to_string(), mark: true, ..begin() });
                end_word(&mut cur, &mut coming, i + 1);
            }
            None if shell && (c == '<' || c == '>' || (c == '&' && next == Some('>'))) => {
                // The number before it (`2>`) is the redirect's, and so is the variable that is given one (`{fd}>`).
                let fd = |t: &str| t.chars().all(|d| d.is_ascii_digit()) || braced(t).is_some_and(is_name);
                if cur.as_ref().is_some_and(|w| !w.quoted && fd(&w.text)) {
                    cur = None;
                }
                end_word(&mut cur, &mut coming, i);
                let from = i;
                while matches!(chars.get(i + 1), Some('<' | '>' | '&' | '|')) {
                    i += 1;
                }
                coming = if chars[from..=i] == ['<', '<', '<'] { Next::Text } else { Next::Target };
            }
            None => cur.get_or_insert_with(begin).text.push(c),
        }
        i += 1;
    }
    end_word(&mut cur, &mut coming, chars.len());
    (out, texts)
}

fn braced(text: &str) -> Option<&str> {
    text.strip_prefix('{')?.strip_suffix('}')
}

/// The commands of a line as cmd.exe parts them: at `&` and `|` outside double quotes, where `^` escapes. It has no
/// single quotes and no other escapes, so `echo it's & rm x` and `dir "C:\a\" & rm x` each hold two.
pub(super) fn cmd_parts(text: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '^' if !quoted => {
                cur.push(c);
                cur.extend(chars.next());
            }
            '&' | '|' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => {
                quoted ^= c == '"';
                cur.push(c);
            }
        }
    }
    out.push(cur);
    out.retain(|p| !p.trim().is_empty());
    out
}

/// The text of `$'…'`: a character by its number (`\x72`, `\162`, `\u0072`), and any other escaped one as itself.
fn ansi(chars: &[char], out: &mut String) {
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\\' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let (radix, from, most) = match chars.get(i + 1) {
            Some('x') => (16, i + 2, 2),
            Some('u') => (16, i + 2, 4),
            Some('U') => (16, i + 2, 8),
            Some('0'..='7') => (8, i + 1, 3),
            other => {
                out.extend(match other {
                    Some('n') => Some('\n'),
                    Some('t') => Some('\t'),
                    other => other.copied(),
                });
                i += 2;
                continue;
            }
        };
        let digits: String =
            chars[from.min(chars.len())..].iter().take(most).take_while(|c| c.is_digit(radix)).collect();
        out.extend(u32::from_str_radix(&digits, radix).ok().and_then(char::from_u32));
        i = from + digits.len();
    }
}
