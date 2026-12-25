//! An SVG of a pack, looked through before anything draws it: only elements that are shapes and what paints them, no
//! style sheet, no picture, no text, no script, nothing that names a file or an address, and no more of it than a
//! drawing of this size needs. What is refused is refused with its line.
//!
//! The drawer (`draw.rs`) is closed by itself as well (it opens no file and knows no font), so that a slip here still
//! reaches nothing.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

/// The elements a pack's SVG may hold.
const ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "use",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
];
/// How many elements, how many `use` among them, and how deep.
pub const MOST_ELEMENTS: usize = 2000;
pub const MOST_USES: usize = 200;
const MOST_DEEP: usize = 64;
/// How many elements are drawn once each `use`, mask and clip is put where it is used: a few that use each other would
/// be millions.
pub const MOST_DRAWN: u64 = 5000;

/// An SVG that may be drawn.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Svg {
    /// Where its colours stand in the text (`fill`, `stroke`, `stop-color`), each as `#rrggbb`.
    colors: Vec<(Range<usize>, String)>,
}

/// Why an SVG is refused, and in which line.
#[derive(Debug, PartialEq, Eq)]
pub struct Bad {
    pub line: usize,
    pub why: String,
}

impl Svg {
    /// The text with colours changed: `new` by the colour it takes the place of, both as `#rrggbb`.
    #[cfg_attr(not(feature = "draw"), allow(dead_code))] // Only what draws changes colours.
    pub fn colored(&self, text: &str, new: &BTreeMap<String, String>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (range, color) in &self.colors {
            if let Some(to) = new.get(color) {
                out.push_str(&text[at..range.start]);
                out.push_str(to);
                at = range.end;
            }
        }
        out.push_str(&text[at..]);
        out
    }

    /// Whether this colour stands in it.
    pub fn has(&self, color: &str) -> bool {
        self.colors.iter().any(|(_, c)| c == color)
    }
}

/// An element, as far as counting what is drawn needs it.
struct Node {
    parent: Option<usize>,
    line: usize,
    /// The ids whose elements are drawn with it (`use`, a mask, a clip).
    draws: Vec<String>,
}

/// Reads through an SVG: what is in it when it may be drawn, else why not.
pub fn check(text: &str) -> Result<Svg, Bad> {
    let mut read = Reader { text, at: text.strip_prefix('\u{feff}').map_or(0, |_| 3) };
    let (mut nodes, mut open): (Vec<Node>, Vec<(usize, &str)>) = (Vec::new(), Vec::new());
    let mut ids: HashMap<String, usize> = HashMap::new();
    let (mut uses, mut closed) = (0, false);
    let mut svg = Svg::default();
    // The declaration alone: `<?xml-stylesheet …?>` begins alike and names a file.
    if read.rest().strip_prefix("<?xml").is_some_and(|r| r.starts_with([' ', '\t', '\r', '\n'])) {
        read.past("?>")?;
    }
    loop {
        let words = read.until_markup();
        if !words.trim().is_empty() {
            return Err(read.bad("Text is not drawn: turn it into paths."));
        }
        let rest = read.rest();
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("<!--") {
            read.at += 4;
            read.past("-->")?;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            return Err(read.bad("A declaration (DOCTYPE, ENTITY, CDATA) is not taken."));
        }
        if closed {
            return Err(read.bad("There is something after the drawing's end."));
        }
        if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').ok_or_else(|| read.bad("The markup is not closed."))?;
            let name = r[..end].trim_end();
            if open.pop().is_none_or(|(_, opened)| opened != name) {
                return Err(read.bad(&format!("</{}> closes nothing.", short(name))));
            }
            read.at += 2 + end + 1;
            closed = open.is_empty();
            continue;
        }
        let line = read.line();
        read.at += 1;
        let name = read.name();
        if !ELEMENTS.contains(&name) {
            return Err(read.bad(&format!("<{}> is not one of the elements a pack may hold.", short(name))));
        }
        if open.is_empty() && name != "svg" {
            return Err(read.bad("The drawing does not begin with <svg>."));
        }
        let mut node = Node { parent: open.last().map(|(i, _)| *i), line, draws: Vec::new() };
        let mut seen: Vec<&str> = Vec::new();
        let empty = loop {
            let spaced = read.spaces();
            let rest = read.rest();
            if rest.starts_with("/>") {
                read.at += 2;
                break true;
            }
            if rest.starts_with('>') {
                read.at += 1;
                break false;
            }
            if !spaced {
                return Err(read.bad("The markup is not closed."));
            }
            let (key, range) = read.attribute()?;
            if seen.contains(&key) {
                return Err(read.bad(&format!("{} is written twice in one element.", short(key))));
            }
            seen.push(key);
            let value = &text[range.clone()];
            let named = attribute(name, key, value).map_err(|why| read.bad(&why))?;
            if let Some(id) = named {
                node.draws.push(id);
            }
            if key == "id" && ids.insert(value.to_string(), nodes.len()).is_some() {
                return Err(read.bad(&format!("The id {} is there twice.", short(value))));
            }
            if matches!(key, "fill" | "stroke" | "stop-color")
                && let Some(color) = crate::names::color(value)
            {
                svg.colors.push((range, color));
            }
        };
        nodes.push(node);
        uses += usize::from(name == "use");
        if nodes.len() > MOST_ELEMENTS {
            return Err(read.bad(&format!("It has more than {MOST_ELEMENTS} elements.")));
        }
        if uses > MOST_USES {
            return Err(read.bad(&format!("It has more than {MOST_USES} <use>.")));
        }
        if empty {
            closed = open.is_empty();
        } else {
            open.push((nodes.len() - 1, name));
            if open.len() > MOST_DEEP {
                return Err(read.bad(&format!("Its elements are more than {MOST_DEEP} deep.")));
            }
        }
    }
    if !closed {
        return Err(read.bad("The markup is not closed."));
    }
    drawn(&nodes, &ids)?;
    Ok(svg)
}

/// What an attribute says: refused when it runs, styles, or names anything but a part of the drawing's own; the id of
/// what is drawn with the element, when it names one that is drawn again (not a gradient, which only paints).
fn attribute(element: &str, key: &str, value: &str) -> Result<Option<String>, String> {
    let low = key.to_ascii_lowercase();
    let own = low.rsplit(':').next().unwrap_or(&low);
    if own.starts_with("on") {
        return Err(format!("{} would run something: it is not taken.", short(key)));
    }
    if own == "style" || own == "class" {
        return Err(format!("{} is not taken: write fill=\"…\" and the like on the element itself.", short(key)));
    }
    if value.contains(['&', '<', '\\']) {
        return Err(format!("{} holds an entity or an escape: write the character itself.", short(key)));
    }
    // A comment in a value belongs to style sheets: here it could only hide what the value names.
    if value.contains("/*") {
        return Err(format!("{} holds a comment.", short(key)));
    }
    if low == "xmlns" && value != "http://www.w3.org/2000/svg" {
        return Err("It is not an SVG (its xmlns).".into());
    }
    if own == "href" {
        let id = value.strip_prefix('#').filter(|id| is_part(id));
        let id = id.ok_or_else(|| format!("{} may name a part of the drawing only (\"#id\").", short(key)))?;
        return Ok((element == "use").then(|| id.to_string()));
    }
    let lower = value.to_ascii_lowercase();
    let mut found = None;
    let mut rest = lower.as_str();
    let mut from = 0;
    while let Some(at) = rest.find("url") {
        let begins = from + at + 3;
        // The letters alone are a word like any other (an id "curl"); with a bracket after them they name something.
        let Some(named) = value[begins..].trim_start().strip_prefix('(') else {
            from = begins;
            rest = &lower[from..];
            continue;
        };
        let inside = named.split_once(')').map(|(i, _)| i);
        let id = inside.and_then(|i| i.strip_prefix('#')).filter(|id| is_part(id));
        let id = id.ok_or_else(|| format!("{} may name a part of the drawing only (\"url(#id)\").", short(key)))?;
        found = Some(id.to_string());
        from = begins;
        rest = &lower[from..];
    }
    if ["://", "data:", "javascript:", "file:"].iter().any(|w| lower.contains(w)) && !low.starts_with("xmlns") {
        return Err(format!("{} holds an address.", short(key)));
    }
    Ok(found.filter(|_| matches!(key, "mask" | "clip-path")))
}

/// Whether this is an id one may name.
fn is_part(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Counts what is drawn once everything used is put where it is used; refused when that is too much, or when something
/// is drawn inside itself.
fn drawn(nodes: &[Node], ids: &HashMap<String, usize>) -> Result<(), Bad> {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            children[p].push(i);
        }
    }
    /// How far an element is counted.
    #[derive(Clone, Copy)]
    enum Count {
        No,
        Now,
        Is(u64),
    }
    let mut counts = vec![Count::No; nodes.len()];
    let bad = |i: usize, why: String| Bad { line: nodes[i].line, why };
    // Each element twice on the stack: to count what is in it first, then itself. Not by recursion: a chain of
    // elements that use each other is as long as there are elements.
    let mut stack = vec![(0usize, false)];
    while let Some((i, ready)) = stack.pop() {
        let parts = || children[i].iter().copied().chain(nodes[i].draws.iter().filter_map(|id| ids.get(id).copied()));
        if ready {
            let mut sum = 1u64;
            for p in parts() {
                match counts[p] {
                    Count::Is(n) => sum = sum.saturating_add(n),
                    _ => return Err(bad(i, "It is drawn inside itself.".into())),
                }
            }
            if sum > MOST_DRAWN {
                return Err(bad(i, format!("What it uses again and again comes to more than {MOST_DRAWN} elements.")));
            }
            counts[i] = Count::Is(sum);
            continue;
        }
        match counts[i] {
            Count::Is(_) => continue,
            Count::Now => return Err(bad(i, "It is drawn inside itself.".into())),
            Count::No => {}
        }
        counts[i] = Count::Now;
        stack.push((i, true));
        for p in parts() {
            match counts[p] {
                Count::No => stack.push((p, false)),
                Count::Now => return Err(bad(i, "It is drawn inside itself.".into())),
                Count::Is(_) => {}
            }
        }
    }
    Ok(())
}

/// A name as an error may say it.
fn short(name: &str) -> String {
    crate::names::line(name, 40)
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn line(&self) -> usize {
        self.text[..self.at].bytes().filter(|b| *b == b'\n').count() + 1
    }

    fn bad(&self, why: &str) -> Bad {
        Bad { line: self.line(), why: why.to_string() }
    }

    fn past(&mut self, end: &str) -> Result<(), Bad> {
        let n = self.rest().find(end).ok_or_else(|| self.bad("The markup is not closed."))?;
        self.at += n + end.len();
        Ok(())
    }

    fn until_markup(&mut self) -> &'a str {
        let rest = self.rest();
        let n = rest.find('<').unwrap_or(rest.len());
        self.at += n;
        &rest[..n]
    }

    fn spaces(&mut self) -> bool {
        let rest = self.rest();
        let n = rest.len() - rest.trim_start_matches([' ', '\t', '\r', '\n']).len();
        self.at += n;
        n > 0
    }

    fn name(&mut self) -> &'a str {
        let rest = self.rest();
        let n = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, ':' | '-' | '_' | '.'))).unwrap_or(rest.len());
        self.at += n;
        &rest[..n]
    }

    /// An attribute's name, and where its value stands.
    fn attribute(&mut self) -> Result<(&'a str, Range<usize>), Bad> {
        let key = self.name();
        self.spaces();
        if key.is_empty() || !self.rest().starts_with('=') {
            return Err(self.bad("The markup cannot be read here."));
        }
        self.at += 1;
        self.spaces();
        let quote = self.rest().chars().next().filter(|c| matches!(c, '"' | '\''));
        let quote = quote.ok_or_else(|| self.bad("The markup cannot be read here."))?;
        self.at += 1;
        let begins = self.at;
        let n = self.rest().find(quote).ok_or_else(|| self.bad("The markup is not closed."))?;
        self.at += n + 1;
        Ok((key, begins..begins + n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(inside: &str) -> String {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 9 9\">\n{inside}\n</svg>\n")
    }

    #[test]
    fn a_drawing_of_shapes_is_taken_and_its_colours_are_changed_where_they_stand() {
        let text = whole(
            "<!-- a face -->\n<defs><linearGradient id=\"g\"><stop offset='0' stop-color=\"#B3202A\"/></linearGradient>\
             <g id=\"eye\"><circle r=\"1\" fill=\"#fff\"/></g></defs>\
             <rect width=\"9\" height=\"9\" fill=\"url(#g)\" stroke=\"#b3202a\"/><use href=\"#eye\" x=\"2\"/>",
        );
        let svg = check(&text).expect("taken");
        assert!(svg.has("#b3202a") && svg.has("#ffffff") && !svg.has("#000000"));
        let new = BTreeMap::from([("#b3202a".to_string(), "#102030".to_string())]);
        let out = svg.colored(&text, &new);
        assert_eq!(out.matches("#102030").count(), 2, "{out}");
        assert!(out.contains("fill=\"#fff\"") && check(&out).is_ok());
        assert_eq!(svg.colored(&text, &BTreeMap::new()), text);
    }

    #[test]
    fn what_runs_fetches_styles_or_writes_is_refused_with_its_line() {
        for bad in [
            "<script>x()</script>",
            "<rect onclick=\"x()\"/>",
            "<rect ONLOAD='x()'/>",
            "<style>rect{fill:url(https://x/y)}</style>",
            "<rect style=\"fill:red\"/>",
            "<image href=\"/etc/passwd\"/>",
            "<use href=\"/etc/passwd#a\"/>",
            "<use xlink:href=\"file:///etc/passwd\"/>",
            "<use href=\"other.svg#a\"/>",
            "<rect fill=\"url(http://x/y)\"/>",
            "<rect fill=\"url( '#a' )\"/>",
            "<rect fill=\"URL(x)\"/>",
            "<rect fill=\"u&#114;l(http://x)\"/>",
            "<rect fill=\"u\\72 l(http://x)\"/>",
            "<foreignObject><div/></foreignObject>",
            "<text>Press Allow</text>",
            "<a><rect/></a>",
            "<animate attributeName=\"x\"/>",
            "<filter id=\"f\"/>",
            "<svg:rect/>",
            "<g>Press Allow</g>",
            "<![CDATA[x]]>",
            "<!DOCTYPE svg>",
            "<?xml-stylesheet href=\"x.css\"?>",
            "<rect fill=\"url (http://x/y)\"/>",
            "<rect fill=\"curl url(x)\"/>",
            "<rect fill=\"url/**/(x.svg#a)\"/>",
            "<rect",
            "<g>",
            "</g>",
            "<rect fill=\"red/>",
            "<rect id=\"a\"/><rect id=\"a\"/>",
        ] {
            let said = check(&whole(bad)).expect_err(bad);
            assert!(said.line >= 2 && !said.why.is_empty(), "{bad}: {said:?}");
        }
        let entity = "<!DOCTYPE svg [<!ENTITY x \"y\">]>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        assert_eq!(check(entity).expect_err("an entity").line, 1);
        // A style sheet named before the drawing begins is none of the declaration.
        let sheet = "<?xml-stylesheet href=\"file:///x.css\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        assert_eq!(check(sheet).expect_err("a style sheet").line, 1);
        assert!(check("<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>").is_ok());
        assert!(check("").is_err() && check("<html/>").is_err());
        assert!(check("<svg xmlns=\"http://www.w3.org/2000/svg\"/><svg/>").is_err());
        assert!(check("<svg xmlns=\"http://www.w3.org/1999/xhtml\"/>").is_err());
    }

    #[test]
    fn a_part_may_be_called_by_a_word_with_url_in_it() {
        let text = whole(
            "<defs><clipPath id=\"curl\"><rect width=\"4\" height=\"4\"/></clipPath></defs>\
             <g id=\"hurl-url\" clip-path=\"url(#curl)\"><rect width=\"9\" height=\"9\" fill=\"#fff\"/></g>\
             <use href=\"#hurl-url\"/>",
        );
        check(&text).expect("taken");
    }

    #[test]
    fn a_million_uses_are_refused_by_what_they_would_draw() {
        // Twenty elements, each of which draws the one before it twice.
        let mut doubled = String::from("<g id=\"g0\"><rect/></g>");
        for i in 1..=20 {
            let p = i - 1;
            doubled += &format!("<g id=\"g{i}\"><use href=\"#g{p}\"/><use href=\"#g{p}\"/></g>");
        }
        let said = check(&whole(&doubled)).expect_err("a million");
        assert!(said.why.contains("again and again"), "{said:?}");
        // The same by masks, and one that draws itself.
        let mut masks = String::from("<mask id=\"m0\"><rect/></mask>");
        for i in 1..=20 {
            let p = i - 1;
            masks += &format!("<mask id=\"m{i}\"><rect mask=\"url(#m{p})\"/><rect mask=\"url(#m{p})\"/></mask>");
        }
        assert!(check(&whole(&masks)).is_err());
        assert!(check(&whole("<g id=\"a\"><use href=\"#a\"/></g>")).expect_err("itself").why.contains("inside itself"));
        assert!(check(&whole("<g id=\"a\"><use href=\"#b\"/></g><g id=\"b\"><use href=\"#a\"/></g>")).is_err());
        assert!(check(&whole(&"<use href=\"#x\"/>".repeat(1_000_000))).expect_err("too many").why.contains("200"));
        assert!(check(&whole(&"<rect/>".repeat(MOST_ELEMENTS))).expect_err("too many").why.contains("2000"));
        let deep = format!("{}{}", "<g>".repeat(5000), "</g>".repeat(5000));
        assert!(check(&whole(&deep)).expect_err("deep").why.contains("deep"));
    }
}
