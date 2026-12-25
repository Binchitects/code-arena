//! Mermaid drawn by this program itself (mermaid-rs-renderer), where neither mermaid-cli nor a Chrome with a local
//! mermaid.js is here. Its drawings look plainer than Mermaid's own, so those two come first when they are here.
//!
//! The drawing runs in a process of its own: this program run again with [`CHILD`], in a folder of its own under the
//! data folder's `diagrams`, the source and the theme in files there and the SVG written back. A source a model wrote
//! can make its layout run for minutes or a parser panic (which ends a release build's process), and a thread cannot
//! be stopped: a process can. It is stopped when it takes longer than [`TIMEOUT`] (by the driver, and by itself, should
//! the driver end first), and on Unix it may use [`MOST_MEMORY`] and as many seconds of the processor. Whatever stops
//! it, the reply is the same as for mermaid-cli: an error under the code.
//!
//! What it draws is read again before it is sent: a link (`click … href`) or a picture is taken out, and anything in
//! its markup that could run or fetch (a script, an `on…` attribute, `href` left, `foreignObject`, an address in a
//! style) refuses the whole drawing; its words (a label that says `href`) are words. A
//! drawing with no shape (what it makes of brackets not closed) is an error, not an empty picture.
//!
//! Its text is measured in the first font of [`ca_core::SANS`] installed, the one the window draws an SVG's text in.
//! The library keeps a copy of that font (`mmdr/font-cache/`, under `XDG_CACHE_HOME`, on every system), so each
//! drawing after the first reads that file and not all the system's fonts: it is pointed at the data folder's
//! `diagrams`. No copy there after a drawing means none of those fonts is installed: the diagram's code is shown, as
//! where nothing draws diagrams.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// The first argument this program is run with to draw a diagram (in the folder it is started in).
pub const CHILD: &str = "__draw-mermaid";
/// How long a diagram is given before its drawing is stopped (a flowchart of some 800 edges takes as long).
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest SVG taken.
const MOST_SVG: u64 = 8 * 1024 * 1024;
/// The most memory the drawing may take (Unix).
#[cfg(unix)]
const MOST_MEMORY: u64 = 2 * 1024 * 1024 * 1024;

/// This program, to be run again to draw, the folder it draws in, and the queue its drawings wait in.
pub struct Native {
    pub program: PathBuf,
    pub folder: PathBuf,
    pub queue: &'static Queue,
}

/// The queue of this program's drawings: [`AT_ONCE`] are drawn at once, so that one that takes all its time holds
/// back no other; at most [`MOST_WAITING`] wait (each a thread), the others are told so; and a source that took all
/// its time is not drawn again (its error at once, as a session opened again asks for all its diagrams again).
pub struct Queue {
    at_once: usize,
    most_waiting: usize,
    /// How many are drawn, and how many wait.
    now: std::sync::Mutex<(usize, usize)>,
    freed: std::sync::Condvar,
    /// The sources that took all their time (their hashes, the last [`MOST_SLOW`]).
    slow: std::sync::Mutex<std::collections::VecDeque<u64>>,
}

/// How many drawings are drawn at once (each a process of one thread, up to [`MOST_MEMORY`]).
pub const AT_ONCE: usize = 2;
/// How many drawings may wait for their turn.
pub const MOST_WAITING: usize = 64;
/// How many sources that took all their time are kept.
const MOST_SLOW: usize = 256;

/// The program's own queue.
pub static QUEUE: Queue = Queue::new(AT_ONCE, MOST_WAITING);

impl Queue {
    pub const fn new(at_once: usize, most_waiting: usize) -> Queue {
        Queue {
            at_once,
            most_waiting,
            now: std::sync::Mutex::new((0, 0)),
            freed: std::sync::Condvar::new(),
            slow: std::sync::Mutex::new(std::collections::VecDeque::new()),
        }
    }

    /// A turn to draw, once one is free (none: too many wait); it ends when dropped.
    fn turn(&self) -> Option<Turn<'_>> {
        let mut now = self.now.lock().unwrap_or_else(|e| e.into_inner());
        if now.0 >= self.at_once && now.1 >= self.most_waiting {
            return None;
        }
        now.1 += 1;
        while now.0 >= self.at_once {
            now = self.freed.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        now.1 -= 1;
        now.0 += 1;
        Some(Turn(self))
    }

    fn was_slow(&self, key: u64) -> bool {
        self.slow.lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
    }

    fn slow(&self, key: u64) {
        let mut slow = self.slow.lock().unwrap_or_else(|e| e.into_inner());
        if !slow.contains(&key) {
            if slow.len() >= MOST_SLOW {
                slow.pop_front();
            }
            slow.push_back(key);
        }
    }
}

/// A drawing's turn in the queue.
struct Turn<'a>(&'a Queue);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.now.lock().unwrap_or_else(|e| e.into_inner()).0 -= 1;
        self.0.freed.notify_one();
    }
}

impl Native {
    /// The drawer for a data folder; none in this crate's own tests (the program is the tests' then, which does not
    /// draw).
    pub fn of(data: &Path) -> Option<Native> {
        if cfg!(test) {
            return None;
        }
        Some(Native { program: own_program()?, folder: data.join("diagrams"), queue: &QUEUE })
    }

    /// The diagram drawn, as a reply's `svg`, or why not: once its turn in the queue came.
    pub fn draw(&self, source: &str, theme: &mermaid_rs_renderer::Theme, timeout: Duration) -> Drawn {
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            source.hash(&mut h);
            h.finish()
        };
        let slow =
            || Drawn::Failed(format!("It took longer than {} seconds when it was drawn before.", timeout.as_secs()));
        if self.queue.was_slow(key) {
            return slow();
        }
        let Some(_turn) = self.queue.turn() else {
            return Drawn::Failed(format!(
                "More than {} diagrams wait to be drawn: it was not.",
                self.queue.most_waiting
            ));
        };
        // Another drawing of it may have taken all its time while this one waited.
        if self.queue.was_slow(key) {
            return slow();
        }
        let start = std::time::Instant::now();
        let drawn = self.draw_now(source, theme, timeout);
        if matches!(drawn, Drawn::Failed(_)) && start.elapsed() >= timeout {
            self.queue.slow(key);
        }
        drawn
    }

    fn draw_now(&self, source: &str, theme: &mermaid_rs_renderer::Theme, timeout: Duration) -> Drawn {
        let dir = match super::Scratch::new_in(&self.folder.join("work")) {
            Ok(d) => d,
            Err(_) => return Drawn::Absent(None),
        };
        let wrote = std::fs::write(dir.0.join("in.mmd"), cleaned(source))
            .and_then(|_| std::fs::write(dir.0.join("theme.json"), serde_json::to_vec(theme).unwrap_or_default()));
        if wrote.is_err() {
            return Drawn::Absent(None);
        }
        let mut cmd = std::process::Command::new(&self.program);
        cmd.arg(CHILD).arg(timeout.as_secs().max(1).to_string()).env("XDG_CACHE_HOME", &self.folder);
        // A second over its own limit: its own watchdog says why first.
        let said = match super::run(cmd, &dir.0, timeout + Duration::from_secs(1)) {
            Ok(_) => read_svg(&dir.0.join("out.svg")),
            Err(super::Ran::Unstarted(_)) => return Drawn::Absent(None),
            Err(super::Ran::Failed(e)) => Err(e),
        };
        let svg = match said.and_then(|svg| safe(&svg)) {
            Ok(svg) => svg,
            Err(e) => return Drawn::Failed(e),
        };
        if !has_font(&self.folder) {
            return Drawn::Absent(Some(format!(
                "None of the fonts diagrams are drawn with is installed ({})",
                ca_core::SANS.join(", ")
            )));
        }
        Drawn::Svg(svg)
    }
}

/// What came of drawing a diagram.
#[derive(Debug, PartialEq)]
pub enum Drawn {
    Svg(String),
    /// It could not be drawn: why (the library's words for a diagram it does not read).
    Failed(String),
    /// It cannot draw here: the program could not be run (nothing said), or no font for its text.
    Absent(Option<String>),
}

/// This program as it can be run again: on Linux the running file itself, which an update may have replaced or
/// removed since; elsewhere its path as it was first asked.
pub fn own_program() -> Option<PathBuf> {
    static FIRST: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let linux = Path::new("/proc/self/exe");
    if cfg!(target_os = "linux") && linux.exists() {
        return Some(linux.to_path_buf());
    }
    FIRST.get_or_init(|| std::env::current_exe().ok()).clone()
}

/// The source without control characters but line breaks and tabs: a NUL in a label makes an SVG no reader takes.
pub fn cleaned(source: &str) -> String {
    source.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

fn read_svg(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|_| "It drew nothing.".to_string())?.len();
    if size > MOST_SVG {
        return Err(format!("Its drawing is larger than {} MB.", MOST_SVG / 1024 / 1024));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Whether a font was kept for measuring: the library keeps one once it found one.
fn has_font(folder: &Path) -> bool {
    std::fs::read_dir(folder.join("mmdr/font-cache"))
        .map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "font")))
        .unwrap_or(false)
}

/// The elements an SVG draws something with.
const SHAPES: &[&str] = &["<rect", "<path", "<circle", "<ellipse", "<polygon", "<polyline", "<line", "<text"];

/// A drawing as it may be sent: its links' and pictures' elements taken out (what a link wrapped is kept), and
/// refused when anything that runs or fetches is left, or when it draws nothing but its background.
pub fn safe(svg: &str) -> Result<String, String> {
    let svg = svg.trim();
    if !svg.starts_with("<svg") || !svg.ends_with("</svg>") {
        return Err("It drew no SVG.".into());
    }
    let mut out = without(svg, "<a ", "<a>", ">", false);
    out = out.replace("</a>", "");
    out = without(&out, "<image", "<image", ">", true);
    refused(&out).map_err(|bad| format!("Its drawing was refused: it holds {bad}."))?;
    let lower = out.to_ascii_lowercase();
    // Its background is a rectangle of its own; the markers are in `<defs>`, drawn only where a line uses them.
    let mut body = lower.clone();
    while let (Some(a), Some(b)) = (body.find("<defs"), body.find("</defs>")) {
        if b < a {
            break;
        }
        body.replace_range(a..b + "</defs>".len(), "");
    }
    let drawn: usize = SHAPES
        .iter()
        .map(|s| {
            body.match_indices(s)
                .filter(|(at, _)| matches!(body.as_bytes().get(at + s.len()), Some(b' ' | b'/' | b'>')))
                .count()
        })
        .sum();
    if drawn <= 1 {
        return Err("It drew nothing: the diagram has no shape it could read (a bracket not closed?).".into());
    }
    Ok(out)
}

/// Elements that run, show another document or another part of this one, or change an attribute as time goes.
const REFUSED: &[&str] = &[
    "script",
    "foreignobject",
    "iframe",
    "embed",
    "object",
    "use",
    "image",
    "feimage",
    "a",
    "animate",
    "animatemotion",
    "animatetransform",
    "set",
    "handler",
    "listener",
    "link",
    "audio",
    "video",
    "base",
    "meta",
];

/// Whether an SVG holds what could run or fetch, read as its markup and not as its words (a label may say `href`): an
/// element of [`REFUSED`], an attribute that runs (`on…`, as a style the library writes unescaped can make one) or
/// links (`…href`), an address in an attribute's value or in a style sheet (`url(…)` but to a part of the drawing's
/// own, `url(#…)`), a declaration (`<!DOCTYPE`, `<!ENTITY`), or markup not closed. The error says which.
fn refused(svg: &str) -> Result<(), String> {
    let unclosed = || "markup not closed".to_string();
    let b = svg.as_bytes();
    let blank = |j: &mut usize| {
        while b.get(*j).is_some_and(u8::is_ascii_whitespace) {
            *j += 1;
        }
    };
    let (mut i, mut style) = (0, false);
    while let Some(lt) = svg[i..].find('<').map(|n| i + n) {
        // Words: read only in a style sheet.
        if style {
            sheet(&svg[i..lt])?;
        }
        let rest = &svg[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            i = lt + 4 + r.find("-->").ok_or_else(unclosed)? + 3;
            continue;
        }
        if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").ok_or_else(unclosed)?;
            if style {
                sheet(&r[..end])?;
            }
            i = lt + 9 + end + 3;
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            return Err("a declaration".into());
        }
        let closing = rest.starts_with("</");
        let at = lt + if closing { 2 } else { 1 };
        let name_end =
            svg[at..].find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').ok_or_else(unclosed)?;
        let name = svg[at..at + name_end].to_ascii_lowercase();
        let local = name.rsplit(':').next().unwrap_or("");
        if REFUSED.contains(&local) {
            return Err(format!("<{local}>"));
        }
        // Its attributes, to its `>`.
        let mut j = at + name_end;
        let mut empty = false;
        loop {
            blank(&mut j);
            match *b.get(j).ok_or_else(unclosed)? {
                b'>' => break,
                b'/' => {
                    empty = true;
                    j += 1;
                    continue;
                }
                _ => empty = false,
            }
            let key_end = svg[j..].find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '>' || c == '/');
            let key = svg[j..j + key_end.ok_or_else(unclosed)?].to_ascii_lowercase();
            j += key.len();
            let attribute = key.rsplit(':').next().unwrap_or("");
            if attribute.starts_with("on") || attribute.contains("href") {
                return Err(format!("an attribute {key}"));
            }
            blank(&mut j);
            if b.get(j) != Some(&b'=') {
                continue;
            }
            j += 1;
            blank(&mut j);
            let value = match *b.get(j).ok_or_else(unclosed)? {
                q @ (b'"' | b'\'') => {
                    let end = j + 1 + svg[j + 1..].find(q as char).ok_or_else(unclosed)?;
                    let value = &svg[j + 1..end];
                    j = end + 1;
                    value
                }
                _ => {
                    let end = svg[j..].find(|c: char| c.is_ascii_whitespace() || c == '>').ok_or_else(unclosed)?;
                    let value = &svg[j..j + end];
                    j += end;
                    value
                }
            };
            sheet(value)?;
        }
        if local == "style" {
            style = !closing && !empty;
        }
        i = j + 1;
    }
    if style { Err("a style sheet not closed".into()) } else { Ok(()) }
}

/// What in a style sheet (or an attribute's value, which a style may be) could fetch or run, as the error.
fn sheet(css: &str) -> Result<(), String> {
    // As the reader reads it: its character references decoded (`u&#114;l(` is `url(`); and no CSS escape (`u\72 l(`).
    let lower = decoded(css).to_ascii_lowercase();
    if lower.contains('\\') {
        return Err("an escape".into());
    }
    for bad in ["javascript:", "@import", "expression(", "behavior:", "-moz-binding"] {
        if lower.contains(bad) {
            return Err(bad.to_string());
        }
    }
    // `url(` but to a part of the drawing's own (`url(#arrow)`, quoted or not).
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        if !rest.trim_start().trim_start_matches(['"', '\'']).starts_with('#') {
            return Err("an address, url(".into());
        }
    }
    Ok(())
}

/// Markup's text with its character references (`&#114;`, `&#x72;`, `&amp;` and the like) as the characters they are.
fn decoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let named = rest[1..].find(';').map(|end| &rest[1..1 + end]).filter(|n| n.len() <= 10);
        let c = named.and_then(|n| match n {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let n = n.strip_prefix('#')?;
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(code)
            }
        });
        match (named, c) {
            (Some(n), Some(c)) => {
                out.push(c);
                rest = &rest[n.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text with every element that begins with `open` (or is `bare`) taken out up to its first `close`, with what
/// it holds when it is empty (`<x …/>`) or `whole`.
fn without(text: &str, open: &str, bare: &str, close: &str, whole: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let at = [rest.find(open), rest.find(bare)].into_iter().flatten().min();
        let Some(at) = at else { break };
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find(close) else {
            rest = "";
            break;
        };
        let tag = &rest[at..at + end + close.len()];
        rest = &rest[at + tag.len()..];
        // `<image …>…</image>`: what it holds too.
        if whole && !tag.ends_with("/>") {
            rest = rest.find("</image>").map(|e| &rest[e + "</image>".len()..]).unwrap_or("");
        }
    }
    out.push_str(rest);
    out
}

/// The colours a theme of the window's is told as: strict `#rrggbb` (anything else is not used, as it is written
/// into the SVG's attributes as it is).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn of(v: &Value) -> Option<Rgb> {
        let h = v.as_str()?.strip_prefix('#')?;
        if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Rgb(n(0)?, n(2)?, n(4)?))
    }

    fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// `self` moved toward `to` by `t` (0: itself, 1: `to`).
    fn mix(self, to: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8;
        Rgb(m(self.0, to.0), m(self.1, to.1), m(self.2, to.2))
    }

    /// Its relative luminance (WCAG).
    #[cfg(test)]
    pub fn luminance(self) -> f32 {
        let c = |v: u8| {
            let s = f32::from(v) / 255.0;
            if s <= 0.039_28 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * c(self.0) + 0.7152 * c(self.1) + 0.0722 * c(self.2)
    }

    /// The contrast of two colours (WCAG), 1 to 21.
    #[cfg(test)]
    pub fn contrast(self, other: Rgb) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// A theme's kind, as VS Code names it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Dark,
    Light,
    Hc,
    HcLight,
}

/// Pie slices for a dark theme: white words on each read at 4.5:1 or more.
const PIE_DARK: [&str; 12] = [
    "#1f5f99", "#a14a00", "#2e7d32", "#b3261e", "#6a3d9a", "#00727a", "#8a5a00", "#ad1457", "#455a64", "#3949ab",
    "#6d4c41", "#00695c",
];
/// For high contrast dark: white words at 7:1 or more.
const PIE_HC: [&str; 12] = [
    "#0b4a8b", "#8a3a00", "#1b5e20", "#9a1c14", "#5b2d8a", "#005c63", "#6d4700", "#8c0f47", "#37474f", "#283593",
    "#5d4037", "#004d40",
];
/// For light themes, high contrast light too: black words at 7:1 or more.
const PIE_LIGHT: [&str; 12] = [
    "#7fb3e6", "#f2a65a", "#8fd18f", "#f08c8c", "#b9a0dd", "#6fcfcf", "#e6c35c", "#f29ac4", "#a7b5bd", "#9fa8e8",
    "#c9a48c", "#7fd1bf",
];

/// The window's theme as the library's: `theme{kind, bg, fg, border, accent}` (each colour `#rrggbb`), with VS
/// Code's defaults for those not told; `dark` says the kind when the theme does not.
pub fn theme(told: &Value, dark: bool) -> mermaid_rs_renderer::Theme {
    let kind = match told["kind"].as_str() {
        Some("hc") => Kind::Hc,
        Some("hcLight") => Kind::HcLight,
        Some("light") => Kind::Light,
        Some("dark") => Kind::Dark,
        _ if dark => Kind::Dark,
        _ => Kind::Light,
    };
    let (bg, fg, border, accent) = match kind {
        Kind::Dark => ("#1e1e1e", "#d4d4d4", "#454545", "#007fd4"),
        Kind::Light => ("#ffffff", "#000000", "#c8c8c8", "#0090f1"),
        Kind::Hc => ("#000000", "#ffffff", "#6fc3df", "#f38518"),
        Kind::HcLight => ("#ffffff", "#292929", "#0f4a85", "#006bbd"),
    };
    let pick =
        |key: &str, d: &str| Rgb::of(&told[key]).or_else(|| Rgb::of(&Value::from(d))).unwrap_or(Rgb(128, 128, 128));
    let (bg, fg, border, accent) = (pick("bg", bg), pick("fg", fg), pick("border", border), pick("accent", accent));
    let hc = matches!(kind, Kind::Hc | Kind::HcLight);
    let darkish = matches!(kind, Kind::Dark | Kind::Hc);
    let note = Rgb(0xe5, 0xc0, 0x7b);
    let tint = |c: Rgb, t: f32| if hc { bg } else { bg.mix(c, t) };
    let node = tint(accent, 0.14);
    let node_border = if hc { border } else { bg.mix(accent, 0.7) };
    let line = if hc { fg } else { bg.mix(fg, 0.75) };
    let words = if darkish { "#ffffff" } else { "#000000" };
    let mut t =
        if darkish { mermaid_rs_renderer::Theme::dark() } else { mermaid_rs_renderer::Theme::mermaid_default() };
    let families: Vec<String> = ca_core::SANS.iter().map(|f| f.to_string()).chain(["sans-serif".into()]).collect();
    t.font_family = families.join(", ");
    t.font_size = 14.0;
    t.primary_color = node.hex();
    t.primary_text_color = fg.hex();
    t.primary_border_color = node_border.hex();
    t.line_color = line.hex();
    t.secondary_color = tint(accent, 0.24).hex();
    t.tertiary_color = tint(fg, 0.06).hex();
    t.edge_label_background = bg.hex();
    t.cluster_background = tint(fg, 0.05).hex();
    t.cluster_border = if hc { border.hex() } else { bg.mix(fg, 0.3).hex() };
    t.background = bg.hex();
    t.sequence_actor_fill = node.hex();
    t.sequence_actor_border = node_border.hex();
    t.sequence_actor_line = line.hex();
    t.sequence_note_fill = tint(note, 0.25).hex();
    t.sequence_note_border = if hc { border.hex() } else { bg.mix(note, 0.7).hex() };
    t.sequence_activation_fill = tint(fg, 0.12).hex();
    t.sequence_activation_border = node_border.hex();
    t.text_color = fg.hex();
    t.pie_colors = match kind {
        Kind::Dark => PIE_DARK,
        Kind::Hc => PIE_HC,
        Kind::Light | Kind::HcLight => PIE_LIGHT,
    }
    .map(str::to_string);
    t.pie_title_text_color = fg.hex();
    t.pie_section_text_color = words.to_string();
    t.pie_legend_text_color = fg.hex();
    t.pie_stroke_color = bg.hex();
    t.pie_outer_stroke_color = if hc { fg.hex() } else { bg.mix(fg, 0.4).hex() };
    t.pie_opacity = 1.0;
    t
}

/// `code-arena __draw-mermaid [SECONDS]`, in the folder of one drawing: its `in.mmd` drawn with its `theme.json`
/// into `out.svg`. Ends of itself after SECONDS (at most a minute); what it could not draw is said on stderr.
pub fn child(args: &[std::ffi::OsString]) -> i32 {
    let seconds = args.first().and_then(|a| a.to_str()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(10).clamp(1, 60);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(seconds));
        eprintln!("It took longer than {seconds} seconds.");
        std::process::exit(124);
    });
    #[cfg(unix)]
    {
        use nix::sys::resource::{Resource, setrlimit};
        let _ = setrlimit(Resource::RLIMIT_CPU, seconds + 2, seconds + 3);
        let _ = setrlimit(Resource::RLIMIT_AS, MOST_MEMORY, MOST_MEMORY);
    }
    let Ok(source) = std::fs::read_to_string("in.mmd") else {
        eprintln!("No diagram to draw.");
        return 2;
    };
    let theme = std::fs::read("theme.json")
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(mermaid_rs_renderer::Theme::modern);
    // Not the library's own check first: it refuses what Mermaid draws (`<<interface>>` in a class).
    let parsed = match mermaid_rs_renderer::parse_mermaid(&cleaned(&source)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let config = mermaid_rs_renderer::LayoutConfig::default();
    let layout = mermaid_rs_renderer::compute_layout(&parsed.graph, &theme, &config);
    let svg = mermaid_rs_renderer::render_svg(&layout, &theme, &config);
    if svg.len() as u64 > MOST_SVG {
        eprintln!("Its drawing is larger than {} MB.", MOST_SVG / 1024 / 1024);
        return 1;
    }
    match std::fs::write("out.svg", svg) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_drawing_keeps_its_shapes_and_loses_its_links_and_pictures() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="9" height="9" fill="#fff"/><a href="javascript:alert(1)" xlink:href="javascript:alert(1)"><g><rect x="1"/><text>A</text></g></a><image width="9" xlink:href="data:image/svg+xml;base64,AA=="/></svg>"##;
        let got = safe(svg).expect("kept");
        assert!(got.contains(r#"<g><rect x="1"/><text>A</text></g>"#), "{got}");
        assert!(!got.contains("href") && !got.contains("<a") && !got.contains("<image"), "{got}");
        for bad in [
            r#"<svg><rect/><rect/><script>x()</script></svg>"#,
            r#"<svg><rect/><foreignObject><div/></foreignObject><rect/></svg>"#,
            r#"<svg><rect/><rect style="fill:url(http://x/y)"/></svg>"#,
            r#"<svg><rect/><use href="\#a"/><rect/></svg>"#,
            r#"<svg><rect/><rect onclick="javascript:x"/></svg>"#,
            // What `style A fill:red" onload="alert(1)` makes: the library writes a style's values unescaped.
            r##"<svg><rect/><rect fill="red" onload="alert(1)" stroke="#000"/></svg>"##,
            r#"<svg><rect/><rect fill='red' ONCLICK = x/></svg>"#,
            r#"<svg><rect/><rect/><svg:script>x()</svg:script></svg>"#,
            r#"<svg><rect/><rect/><style>rect { fill: url(https://x/y) }</style></svg>"#,
            r#"<svg><rect/><rect/><style><![CDATA[@import "x.css";]]></style></svg>"#,
            r#"<svg><rect/><rect/><animate attributeName="fill"/></svg>"#,
            r#"<svg><rect/><rect fill="url( 'http://x' )"/></svg>"#,
            r#"<svg><rect/><rect fill="u&#114;l(http://x)"/></svg>"#,
            r#"<svg><rect/><rect style="fill: u&#x72;l(&quot;http://x&quot;)"/></svg>"#,
            r#"<svg><rect/><rect style="fill: u\72 l(http://x)"/></svg>"#,
            r#"<svg><!DOCTYPE svg [<!ENTITY x "y">]><rect/><rect/></svg>"#,
            r#"<svg><rect/><rect fill="red/></svg>"#,
            "<html><svg></svg></html>",
            "",
        ] {
            assert!(safe(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_drawings_words_are_words_and_its_own_parts_are_kept() {
        // What the library draws of `A[href and javascript: and url(http://x)]-->B`: the label in its text.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="9"><rect width="9" fill="#fff"/><defs><marker id="arrow-0"><path d="M 0 0 L 10 5 z"/></marker></defs><path d="M 1 1" marker-end="url(#arrow-0)" style="fill: url('#g')"/><text font-family="Inter, &quot;Segoe UI&quot;" fill="#0F172A"><tspan x="1" dy="0.00">href and javascript: and</tspan><tspan x="1">url(http://x) onload="x" &lt;script&gt;</tspan></text><!-- a note --></svg>"##;
        assert_eq!(safe(svg).as_deref(), Ok(svg));
    }

    #[test]
    fn what_the_library_draws_is_kept_but_a_style_that_would_run_and_its_words_never_refuse_it() {
        let draw = |src: &str| {
            let parsed = mermaid_rs_renderer::parse_mermaid(src).unwrap_or_else(|e| panic!("{src}: {e}"));
            let (t, config) = (theme(&json!({"kind": "dark"}), true), mermaid_rs_renderer::LayoutConfig::default());
            mermaid_rs_renderer::render_svg(
                &mermaid_rs_renderer::compute_layout(&parsed.graph, &t, &config),
                &t,
                &config,
            )
        };
        for src in [
            "graph TD\nA[href and javascript: and url(http://x)]-->B",
            "sequenceDiagram\nA->>B: hi\nB-->>A: url(http://x) onload=\"x\"",
            "pie title P\n\"a\": 1\n\"b\": 2",
            "classDiagram\nclass A{\n+href()\n}\nA <|-- B",
            "stateDiagram-v2\n[*] --> S\nS --> [*]",
            "graph LR\nA-->B\nclick A href \"https://x\"",
            "erDiagram\nA ||--o{ B : has",
            "gantt\ntitle G\nsection S\nT :a1, 2024-01-01, 3d",
            "graph TD\nsubgraph one\nA-->B\nend\nB-.->C((c))\nC==>D{d}",
        ] {
            let svg = draw(src);
            let kept = safe(&svg).unwrap_or_else(|e| panic!("{src}: {e}\n{svg}"));
            assert!(!kept.contains("href="), "{src}: {kept}");
        }
        for src in [
            "graph TD\nA-->B\nstyle A fill:red\" onload=\"alert(1)",
            "graph TD\nA-->B\nclassDef c fill:blue\" onclick=\"x\nclass B c",
        ] {
            let svg = draw(src);
            assert!(svg.contains(" onload=") || svg.contains(" onclick="), "{svg}");
            assert!(safe(&svg).is_err_and(|e| e.contains("refused")), "{src}");
        }
    }

    #[test]
    fn a_drawing_of_nothing_but_its_background_is_an_error() {
        // What the library draws of brackets not closed: its background, and its markers in `<defs>`.
        let empty = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><rect x="0" y="0" width="16" height="16" fill="#FFFFFF"/><defs><marker id="arrow-0"><path d="M 0 0 L 10 5 z"/></marker></defs></svg>"##;
        assert!(safe(empty).expect_err("an empty drawing").contains("drew nothing"));
        let one = empty.replace("</svg>", r#"<g><rect x="2" width="4" height="4"/></g></svg>"#);
        assert!(safe(&one).is_ok());
    }

    #[test]
    fn control_characters_are_taken_out_of_the_source_but_its_lines() {
        assert_eq!(cleaned("graph TD\r\n  A[\u{0}x\u{1b}]-->B\t%%\u{7f}\n"), "graph TD\n  A[x]-->B\t%%\n");
        assert_eq!(cleaned("A[日本 é]"), "A[日本 é]");
    }

    #[test]
    fn only_strict_hex_colours_are_taken_from_the_window() {
        assert_eq!(Rgb::of(&json!("#1E1e1f")), Some(Rgb(0x1e, 0x1e, 0x1f)));
        for bad in [json!("#fff"), json!("#1e1e1e80"), json!("red"), json!("#1e1e1\"/><script"), json!(3)] {
            assert_eq!(Rgb::of(&bad), None, "{bad}");
        }
        // A colour not taken is the kind's own.
        let t = theme(&json!({"kind": "dark", "bg": "\"><script>", "fg": "#eeeeee"}), true);
        assert_eq!((t.background.as_str(), t.text_color.as_str()), ("#1e1e1e", "#eeeeee"));
    }

    fn pie_ok(kind: &str, bg: &str, fg: &str, least_words: f32) {
        let t = theme(&json!({"kind": kind, "bg": bg, "fg": fg}), kind == "dark" || kind == "hc");
        let words = Rgb::of(&json!(t.pie_section_text_color)).expect("words");
        let bg = Rgb::of(&json!(bg)).expect("bg");
        assert!(words.contrast(bg) >= 7.0, "{kind}: a label outside the pie, on the background");
        for slice in &t.pie_colors {
            let s = Rgb::of(&json!(slice)).expect("slice");
            assert!(words.contrast(s) >= least_words, "{kind}: {slice} {:.2}", words.contrast(s));
            assert!(s.contrast(bg) >= 1.3, "{kind}: {slice} on {bg:?} {:.2}", s.contrast(bg));
        }
        let distinct: std::collections::HashSet<&String> = t.pie_colors.iter().collect();
        assert_eq!(distinct.len(), 12);
        assert_eq!((t.pie_title_text_color.as_str(), t.pie_legend_text_color.as_str()), (fg, fg));
        assert_eq!(t.pie_opacity, 1.0);
        if kind.starts_with("hc") {
            assert_eq!(t.pie_outer_stroke_color, fg, "the pie's edge in the theme's words' colour");
        }
    }

    #[test]
    fn a_pies_slices_and_words_read_in_dark_light_and_high_contrast() {
        pie_ok("dark", "#1e1e1e", "#d4d4d4", 4.5);
        pie_ok("dark", "#282a36", "#f8f8f2", 4.5);
        pie_ok("light", "#ffffff", "#000000", 4.5);
        pie_ok("light", "#fdf6e3", "#657b83", 4.5);
        pie_ok("hc", "#000000", "#ffffff", 7.0);
        pie_ok("hcLight", "#ffffff", "#292929", 7.0);
    }

    #[test]
    fn the_windows_theme_is_the_drawings_and_its_text_is_in_the_windows_fonts() {
        let t = theme(&json!({"kind": "light", "bg": "#fafafa", "fg": "#383a42", "accent": "#526fff"}), false);
        assert_eq!((t.background.as_str(), t.primary_text_color.as_str()), ("#fafafa", "#383a42"));
        assert_ne!(t.primary_color, theme(&json!({"kind": "dark"}), true).primary_color);
        assert!(
            t.font_family.starts_with("Arial, Liberation Sans, DejaVu Sans") && t.font_family.ends_with("sans-serif")
        );
        // High contrast: shapes on the background itself, edged in its border colour.
        let hc = theme(&json!({"kind": "hc", "bg": "#000000", "fg": "#ffffff", "border": "#6fc3df"}), true);
        assert_eq!((hc.primary_color.as_str(), hc.primary_border_color.as_str()), ("#000000", "#6fc3df"));
        assert_eq!(hc.line_color, "#ffffff");
        // Each colour is written as it is in the SVG: all are `#rrggbb` (or the library's own, not the window's).
        for c in [&t.primary_color, &t.line_color, &t.cluster_border, &t.sequence_note_fill, &t.pie_outer_stroke_color]
        {
            assert!(Rgb::of(&json!(c)).is_some(), "{c}");
        }
    }
}
