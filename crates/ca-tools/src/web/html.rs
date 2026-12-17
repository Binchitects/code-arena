//! HTML as readable text, with no parser behind it: a tolerant pass over the tags that keeps what a person would read
//! (headings as `#`, list items as `-`, links as `[text](address)`, table cells divided by `|`, an image's alt text)
//! and drops what they would not (scripts, styles, navigation, footers, anything hidden, comments). Markup that is
//! broken, unclosed or never closed is read as far as it goes, never refused.

use std::collections::HashSet;

use url::Url;

/// What a page says: its title, and its text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Converted {
    pub title: Option<String>,
    pub text: String,
}

/// Elements whose content is not the page's: dropped with what is inside them.
const DROPPED: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "embed", "nav", "footer", "select",
    "datalist", "dialog",
];
const VOID: &[&str] =
    &["br", "hr", "img", "input", "meta", "link", "source", "wbr", "col", "area", "base", "param", "track", "embed"];
/// Elements that stand on their own line.
const LINE: &[&str] = &[
    "div",
    "section",
    "article",
    "main",
    "header",
    "tr",
    "dd",
    "dt",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "fieldset",
    "form",
];
/// Elements set off by a blank line.
const PARA: &[&str] = &["p", "ul", "ol", "table", "blockquote", "pre", "h1", "h2", "h3", "h4", "h5", "h6", "dl", "hr"];

pub fn to_text(html: &str, base: Option<&Url>) -> Converted {
    let mut c = Conv {
        html,
        base,
        out: String::new(),
        space: false,
        pre: 0,
        title: None,
        links: vec![],
        lists: vec![],
        failed: HashSet::new(),
        title_failed: false,
    };
    c.run();
    Converted { title: c.title.map(|t| collapse(&t)).filter(|t| !t.is_empty()), text: tidy(&c.out) }
}

struct Conv<'a> {
    html: &'a str,
    base: Option<&'a Url>,
    out: String,
    /// A space is owed before the next word.
    space: bool,
    pre: usize,
    title: Option<String>,
    /// Each open link: where `[` was put in the output, and its address (none: no text marker was put).
    links: Vec<Option<(usize, String)>>,
    /// Each open list: the number of its next item for an `ol`, none for a `ul`.
    lists: Vec<Option<usize>>,
    /// Elements whose closing tag was not found after some point: not looked for again.
    failed: HashSet<String>,
    /// No `</title` follows some `<title>`: none follows a later one either, so it is not looked for again.
    title_failed: bool,
}

impl Conv<'_> {
    fn run(&mut self) {
        let b = self.html.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let Some(lt) = memchr::memchr(b'<', &b[i..]) else {
                self.text(&self.html[i..]);
                break;
            };
            self.text(&self.html[i..i + lt]);
            i += lt;
            i = self.tag(i);
        }
    }

    /// Reads the markup at `i` (a `<`), and says where the text goes on.
    fn tag(&mut self, i: usize) -> usize {
        let rest = &self.html[i..];
        if rest.starts_with("<!--") {
            return rest.find("-->").map_or(self.html.len(), |e| i + e + 3);
        }
        if rest.starts_with("<![CDATA[") {
            return rest.find("]]>").map_or(self.html.len(), |e| i + e + 3);
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            return rest.find('>').map_or(self.html.len(), |e| i + e + 1);
        }
        let closing = rest.starts_with("</");
        let name_at = if closing { 2 } else { 1 };
        let name: String =
            rest[name_at..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if name.is_empty() || !rest[name_at..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            // A `<` that starts no tag is text.
            self.text("<");
            return i + 1;
        }
        let Some((attrs_end, next)) = tag_end(rest) else {
            // Never closed: the rest is taken as text.
            self.text(rest);
            return self.html.len();
        };
        let attrs = &rest[(name_at + name.len()).min(attrs_end)..attrs_end];
        let after = i + next;
        if closing {
            self.close(&name);
            return after;
        }
        self.open(&name, attrs, after)
    }

    /// An opening tag; where the text goes on (past what it drops).
    fn open(&mut self, name: &str, attrs: &str, after: usize) -> usize {
        let name = name.to_string();
        let n = name.as_str();
        if n == "title" {
            if self.title_failed {
                return after;
            }
            return match find_ci(&self.html[after..], "</title") {
                Some(e) => {
                    self.title.get_or_insert_with(|| decode(&self.html[after..after + e]));
                    skip_tag(self.html, after + e)
                }
                None => {
                    self.title_failed = true;
                    after
                }
            };
        }
        let raw = matches!(n, "script" | "style" | "textarea");
        let hidden = !VOID.contains(&n) && is_hidden(attrs);
        if DROPPED.contains(&n) || hidden || raw {
            if let Some(end) = self.past(n, after, raw) {
                return end;
            }
            if raw {
                // A script that never ends takes the rest of the page.
                return self.html.len();
            }
        }
        match n {
            "br" => self.newline(),
            "hr" => {
                self.para();
                self.out.push_str("---");
                self.para();
            }
            "img" => {
                if let Some(alt) = attr(attrs, "alt").map(|a| collapse(&a)).filter(|a| !a.is_empty()) {
                    self.text(&format!("[image: {alt}]"));
                }
            }
            "a" => {
                let href = attr(attrs, "href").and_then(|h| self.address(&h));
                match href {
                    Some(h) => {
                        self.word_break();
                        self.out.push('[');
                        self.links.push(Some((self.out.len(), h)));
                    }
                    None => self.links.push(None),
                }
            }
            "li" => {
                self.line();
                let item = match self.lists.last_mut() {
                    Some(Some(k)) => {
                        *k += 1;
                        format!("{}. ", *k - 1)
                    }
                    _ => "- ".into(),
                };
                self.out.push_str(&item);
                self.space = false;
            }
            "ul" => {
                self.para();
                self.lists.push(None);
            }
            "ol" => {
                self.para();
                self.lists.push(Some(1));
            }
            "td" | "th" => {
                if !self.out.is_empty() && !self.out.ends_with('\n') {
                    self.out.push_str(" | ");
                    self.space = false;
                }
            }
            "pre" => {
                self.para();
                self.pre += 1;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.para();
                let level = usize::from(n.as_bytes()[1] - b'0');
                self.out.push_str(&"#".repeat(level));
                self.out.push(' ');
                self.space = false;
            }
            _ if PARA.contains(&n) => self.para(),
            _ if LINE.contains(&n) => self.line(),
            _ => {}
        }
        after
    }

    fn close(&mut self, n: &str) {
        match n {
            "a" => {
                if let Some(Some((at, href))) = self.links.pop() {
                    if self.out[at..].trim().is_empty() {
                        // No words inside: no marker.
                        self.out.truncate(at - 1);
                    } else {
                        self.out.push_str(&format!("]({href})"));
                    }
                }
            }
            "ul" | "ol" => {
                self.lists.pop();
                self.para();
            }
            "pre" => {
                self.pre = self.pre.saturating_sub(1);
                self.para();
            }
            "td" | "th" => {}
            _ if PARA.contains(&n) => self.para(),
            _ if LINE.contains(&n) || n == "li" => self.line(),
            _ => {}
        }
    }

    /// Where an element with this name ends, when it is dropped: after its closing tag. `None` when it has none.
    fn past(&mut self, name: &str, from: usize, raw: bool) -> Option<usize> {
        if self.failed.contains(name) {
            return None;
        }
        let end = if raw {
            find_ci(&self.html[from..], &format!("</{name}")).map(|e| skip_tag(self.html, from + e))
        } else {
            self.matching_close(name, from)
        };
        if end.is_none() {
            self.failed.insert(name.to_string());
        }
        end
    }

    /// The end of the element opened just before `from`: past the closing tag that matches it, with the same elements
    /// inside it counted.
    fn matching_close(&self, name: &str, from: usize) -> Option<usize> {
        let b = self.html.as_bytes();
        let mut depth = 1usize;
        let mut i = from;
        while let Some(lt) = memchr::memchr(b'<', &b[i..]) {
            i += lt;
            let rest = &self.html[i..];
            if rest.starts_with("<!--") {
                i += rest.find("-->").map_or(rest.len(), |e| e + 3);
                continue;
            }
            let closing = rest.starts_with("</");
            let at = if closing { 2 } else { 1 };
            let word: String = rest[at..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if word.eq_ignore_ascii_case(name) {
                let (end, next) = tag_end(rest)?;
                if closing {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + next);
                    }
                } else if !rest[..end].ends_with('/') {
                    depth += 1;
                }
                i += next;
            } else {
                i += 1;
            }
        }
        None
    }

    /// A link's address, as it is shown: made whole from the page's, and only where it goes somewhere.
    fn address(&self, href: &str) -> Option<String> {
        let h = href.trim();
        let lower = h.to_ascii_lowercase();
        if h.is_empty()
            || h.starts_with('#')
            || ["javascript:", "data:", "vbscript:", "tel:"].iter().any(|p| lower.starts_with(p))
        {
            return None;
        }
        let whole = match self.base {
            Some(b) => b.join(h).ok()?.to_string(),
            None => h.to_string(),
        };
        Some(whole.replace(')', "%29").replace(' ', "%20"))
    }

    /// Words of the page.
    fn text(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        let t = decode(raw);
        if self.pre > 0 {
            self.out.push_str(&t);
            self.space = false;
            return;
        }
        for c in t.chars() {
            if c.is_whitespace() || c == '\u{a0}' {
                self.space = true;
            } else {
                self.word_break();
                self.out.push(c);
            }
        }
    }

    /// The space owed before a word, unless a line begins.
    fn word_break(&mut self) {
        if self.space && !self.out.is_empty() && !self.out.ends_with(['\n', ' ', '[']) && !self.out.ends_with("| ") {
            self.out.push(' ');
        }
        self.space = false;
    }

    fn newline(&mut self) {
        self.out.push('\n');
        self.space = false;
    }

    /// The line ends, if there are words on it.
    fn line(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.space = false;
    }

    /// A blank line, if there are words before it.
    fn para(&mut self) {
        self.line();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }
}

/// Where a tag ends (its `>`, outside quotes), by index in `rest`, which begins with `<`.
/// Where the attributes of the tag at the start of `rest` end, and where the text goes on after the tag.
fn tag_end(rest: &str) -> Option<(usize, usize)> {
    let mut quote: Option<u8> = None;
    for (k, c) in rest.bytes().enumerate().skip(1) {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'>') => return Some((k, k + 1)),
            // A tag whose quote never closes ends at the next tag's start, not at the end of the page.
            (None, b'<') if k > 1 => return Some((k, k)),
            _ => {}
        }
    }
    None
}

/// Past the `>` of the tag that starts at `at`.
fn skip_tag(html: &str, at: usize) -> usize {
    html[at..].find('>').map_or(html.len(), |e| at + e + 1)
}

/// Whether the page has a `<script` (the scan stops there).
pub fn has_script(html: &str) -> bool {
    find_ci(html, "<script").is_some()
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// An attribute's value (decoded), whichever way it is quoted.
fn attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let at = from + p;
        from = at + name.len();
        let before_ok = at == 0
            || lower.as_bytes()[at - 1].is_ascii_whitespace()
            || matches!(lower.as_bytes()[at - 1], b'"' | b'\'');
        let rest = attrs[from..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        if !before_ok {
            continue;
        }
        let value = value.trim_start();
        let v = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or("").to_string(),
            _ => value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_string(),
        };
        return Some(decode(&v));
    }
    None
}

/// Whether the person would not see the element: `hidden`, `aria-hidden="true"`, `display:none`, a hidden input.
fn is_hidden(attrs: &str) -> bool {
    // The attribute names only: `class="hidden"` is a style's name, not the person not seeing it.
    let mut bare = String::new();
    let mut quote: Option<char> = None;
    for c in attrs.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, c) => bare.push(c.to_ascii_lowercase()),
        }
    }
    let style = attr(attrs, "style").unwrap_or_default().to_ascii_lowercase().replace(' ', "");
    bare.split(|c: char| c.is_whitespace() || c == '=').any(|t| t == "hidden")
        || attr(attrs, "aria-hidden").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || style.contains("display:none")
        || style.contains("visibility:hidden")
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lines with no trailing space, no more than one blank line in a row, no blank line at either end.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            if blank > 0 {
                out.push('\n');
            }
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

/// The character references the web uses most; the rest are left as written.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.as_bytes()[1..].iter().take(11).position(|b| *b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let body = &rest[1..1 + semi];
        let c = match body {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('\u{2013}'),
            "mdash" => Some('\u{2014}'),
            "hellip" => Some('\u{2026}'),
            "lsquo" => Some('\u{2018}'),
            "rsquo" => Some('\u{2019}'),
            "ldquo" => Some('\u{201c}'),
            "rdquo" => Some('\u{201d}'),
            "bull" => Some('\u{2022}'),
            "middot" => Some('\u{b7}'),
            "copy" => Some('\u{a9}'),
            "reg" => Some('\u{ae}'),
            "trade" => Some('\u{2122}'),
            "euro" => Some('\u{20ac}'),
            "pound" => Some('\u{a3}'),
            "laquo" => Some('\u{ab}'),
            "raquo" => Some('\u{bb}'),
            "rarr" => Some('\u{2192}'),
            "larr" => Some('\u{2190}'),
            "iexcl" => Some('\u{a1}'),
            "cent" => Some('\u{a2}'),
            "yen" => Some('\u{a5}'),
            "sect" => Some('\u{a7}'),
            "deg" => Some('\u{b0}'),
            "plusmn" => Some('\u{b1}'),
            "micro" => Some('\u{b5}'),
            "para" => Some('\u{b6}'),
            "frac12" => Some('\u{bd}'),
            "iquest" => Some('\u{bf}'),
            n if latin_letter(n).is_some() => latin_letter(n),
            b if b.starts_with("#x") || b.starts_with("#X") => {
                u32::from_str_radix(&b[2..], 16).ok().and_then(char::from_u32)
            }
            b if b.starts_with('#') => b[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 2..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The Latin-1 letters (U+00C0 to U+00FF) by their names, in order.
const LATIN1: [&str; 64] = [
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute", "Ecirc", "Euml",
    "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute", "Ocirc", "Otilde", "Ouml", "times",
    "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute", "THORN", "szlig", "agrave", "aacute", "acirc", "atilde",
    "auml", "aring", "aelig", "ccedil", "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml",
    "eth", "ntilde", "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

fn latin_letter(name: &str) -> Option<char> {
    LATIN1.iter().position(|n| *n == name).and_then(|k| char::from_u32(0xC0 + k as u32))
}
