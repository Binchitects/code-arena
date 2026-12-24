//! Secrets kept out of what the model reads, the session keeps and the faces show: private keys and tokens of a known
//! shape are found in a tool's output, and each is replaced by a short marker that names its kind
//! (`[secret hidden: GitHub token]`).
//!
//! What it does not do is as deliberate. A hash, a UUID, a commit id, a picture in base64 and a lock file are left
//! alone, and so is a made-up key (`ghp_xxxx…`, one with `example` in it, the alphabet in order): a marker where no
//! secret was costs the work more than a password it did not know. What a file is read with (read_file) is never
//! altered, since what the model reads there it writes back; it is only told to the person. docs/trust.md lists what
//! is not found.
//!
//! The scan is by hand, not by pattern: each byte is looked at a bounded number of times, whatever the text holds, and
//! a text that comes in pieces ([`Stream`]) is held back only from where a secret may have begun.
//!
//! The older checks, which refuse a text rather than alter it (the memory's, the code index's, the browser's names),
//! are in [`named`], each as strict as it was.

pub mod named;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use serde_json::Value;

/// How a marker begins and ends, around its kind.
const OPEN: &str = "[secret hidden: ";
const CLOSE: &str = "]";

const PRIVATE_KEY: &str = "private key";
const GITHUB: &str = "GitHub token";
const GITLAB: &str = "GitLab token";
const SLACK: &str = "Slack token";
const AWS: &str = "AWS key";
const GOOGLE: &str = "Google key";
const API_KEY: &str = "API key";
const ACCESS: &str = "access token";
const SIGNED: &str = "signed token";
const PASSWORD: &str = "password";
const NAMED: &str = "secret value";

/// Every kind a marker names: only these make a text a marker of ours.
const KINDS: &[&str] = &[PRIVATE_KEY, GITHUB, GITLAB, SLACK, AWS, GOOGLE, API_KEY, ACCESS, SIGNED, PASSWORD, NAMED];

/// The most of a token that is held back while it still comes; past it, it is judged by what is there.
const HOLD: usize = 8 * 1024;
/// The most a private key's block is followed: the longest there are take a fifth of it.
const BLOCK: usize = 64 * 1024;
/// What of the text already given is kept to look back on: a value's name, the byte before a token.
const BACK: usize = 96;
/// How much of a token's run is read to judge it.
const JUDGED: usize = 256;

/// Whether secrets are hidden (`tools.hideSecrets`), and which files the person was told of: a session's, shared with
/// its sub-agents and its background commands.
#[derive(Debug)]
pub struct Secrets {
    on: AtomicBool,
    told: Mutex<BTreeSet<String>>,
}

impl Default for Secrets {
    fn default() -> Self {
        Secrets { on: AtomicBool::new(true), told: Mutex::default() }
    }
}

impl Secrets {
    pub fn on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Turned on or off, from the next output on.
    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// `text` with its secrets hidden, or as it is where they are not to be.
    pub fn hide(&self, text: String) -> String {
        if !self.on() {
            return text;
        }
        match hide(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(t) => t,
        }
    }

    /// As [`Self::hide`], for a text whose end was cut off: a token's first part there is hidden too.
    pub fn hide_cut(&self, text: String) -> String {
        if !self.on() {
            return text;
        }
        match hide_cut(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(t) => t,
        }
    }

    /// As [`Self::hide`], for changes that are to be read by their lines' numbers.
    pub fn hide_in_diff(&self, diff: &str) -> String {
        if self.on() { hide_in_diff(diff) } else { diff.to_string() }
    }

    /// Whether the person is to be told that this file holds a secret: once for each file.
    pub fn tell_of(&self, file: &str) -> bool {
        self.told.lock().is_ok_and(|mut t| t.insert(file.to_string()))
    }

    /// What hides the secrets of an output that comes in pieces.
    pub fn stream(&self) -> Stream {
        Stream { on: self.on(), ..Stream::default() }
    }
}

/// `text` with each secret in it replaced by its marker; borrowed when there is none.
pub fn hide(text: &str) -> Cow<'_, str> {
    let hits = scan(text.as_bytes(), 0, End::Whole).hits;
    if hits.is_empty() { Cow::Borrowed(text) } else { Cow::Owned(replaced(text, &hits)) }
}

/// As [`hide`], for a text whose end was cut off: a token's first part there is hidden too.
pub fn hide_cut(text: &str) -> Cow<'_, str> {
    let hits = scan(text.as_bytes(), 0, End::Cut).hits;
    if hits.is_empty() { Cow::Borrowed(text) } else { Cow::Owned(replaced(text, &hits)) }
}

/// As [`hide`], for a diff, or files' changes each under a `=== ` line. Each file's part is read for itself: a key whose
/// end its lines do not show takes no other file's heading with it. And every line keeps its place, so that a hunk's
/// numbers still count its lines: one that went with a key is its sign and `…`, and a hunk's own line stays.
pub fn hide_in_diff(diff: &str) -> String {
    let heads = |line: &str| line.starts_with("diff --git ") || line.starts_with("=== ");
    let mut out = String::with_capacity(diff.len());
    let mut file = |part: &str| {
        let mut at = 0;
        for h in scan(part.as_bytes(), 0, End::Whole).hits {
            out.push_str(part.get(at..h.start).unwrap_or_default());
            out.push_str(&marker(h.kind));
            for line in part.get(h.start..h.end).unwrap_or_default().split('\n').skip(1) {
                out.push('\n');
                if line.starts_with("@@ ") {
                    // What follows its numbers is a line of the file.
                    let end = line[2..].find("@@").map_or(line.len(), |i| i + 4);
                    out.push_str(&line[..end]);
                } else {
                    out.extend(line.chars().next().filter(|c| matches!(c, '+' | '-' | ' ')));
                    out.push('…');
                }
            }
            at = h.end;
        }
        out.push_str(part.get(at..).unwrap_or_default());
    };
    let (mut from, mut at) = (0, 0);
    for line in diff.split_inclusive('\n') {
        if at > from && heads(line) {
            file(&diff[from..at]);
            from = at;
        }
        at += line.len();
    }
    file(&diff[from..]);
    if out.contains("PRIVATE KEY-----") { without_key_ends(&out) } else { out }
}

/// A diff whose lines of context show the last lines of a private key and not its beginning, without them: what leads
/// up to an `END PRIVATE KEY` line, for as long as it is a key's (its last line may be a short one).
fn without_key_ends(diff: &str) -> String {
    // A line's own words, after its number, where it has one, and its sign.
    let lead = |line: &str| {
        let n =
            line.len() - line.trim_start_matches([' ', '\t']).trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = &line[n..];
        n + rest.len() - rest.strip_prefix(['+', '-']).unwrap_or(rest).trim_start_matches([' ', '\t']).len()
    };
    let is_key = |words: &str, last: bool| {
        words.len() >= if last { 1 } else { 40 }
            && words.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    };
    let mut lines: Vec<std::borrow::Cow<'_, str>> = diff.split('\n').map(Into::into).collect();
    for end in 0..lines.len() {
        if !(lines[end].contains("-----END ") && lines[end].contains("PRIVATE KEY-----")) {
            continue;
        }
        let of_key = |i: &usize| {
            let line = lines[*i].trim_end();
            is_key(&line[lead(line).min(line.len())..], *i + 1 == end)
        };
        let first = end - (0..end).rev().take_while(of_key).count();
        for i in first..end {
            let sign = lines[i][..lead(&lines[i])].to_string();
            let words = if i == first { marker(PRIVATE_KEY) } else { "…".into() };
            lines[i] = format!("{sign}{words}").into();
        }
    }
    lines.join("\n")
}

/// The kind of the first secret in `text`, or none.
pub fn found(text: &str) -> Option<&'static str> {
    scan(text.as_bytes(), 0, End::Whole).hits.first().map(|h| h.kind)
}

/// The lines of `text` that hold a secret or a part of one, first and last of each.
pub(crate) fn lines_with(text: &str) -> Vec<(usize, usize)> {
    let line = |at: usize| text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1;
    scan(text.as_bytes(), 0, End::Whole).hits.iter().map(|h| (line(h.start), line(h.end.max(1) - 1))).collect()
}

/// A hit begins and ends beside an ASCII byte of its own, so the text is never cut within a character.
fn replaced(text: &str, hits: &[Hit]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for h in hits {
        out.push_str(text.get(at..h.start).unwrap_or_default());
        out.push_str(&marker(h.kind));
        at = h.end;
    }
    out.push_str(text.get(at..).unwrap_or_default());
    out
}

fn marker(kind: &str) -> String {
    format!("{OPEN}{kind}{CLOSE}")
}

/// The first marker of ours in `text`, and how many there are.
fn markers(text: &str) -> (Option<String>, usize) {
    let (mut first, mut n) = (None, 0);
    for (at, _) in text.match_indices(OPEN) {
        let rest = &text[at + OPEN.len()..];
        if let Some(k) = KINDS.iter().find(|k| rest.strip_prefix(**k).is_some_and(|r| r.starts_with(CLOSE))) {
            n += 1;
            first.get_or_insert_with(|| marker(k));
        }
    }
    (first, n)
}

/// Why an edit is refused: its new text holds a marker that the text it replaces (`old`) does not.
pub fn marker_refused(new: &str, old: &str) -> Option<String> {
    let (first, n) = markers(new);
    let first = first?;
    (n > markers(old).1).then(|| {
        format!(
            "Not done: the new text holds {first}, which stands where Code Arena hid a secret from you. Written, it would take the secret's place. Leave that line out of the change, or have the code read the value from its file or variable."
        )
    })
}

/// As [`marker_refused`], for a call of edit_file or write_file: a file that holds the marker's words already (a text
/// about them) keeps them.
pub fn edit_refused(tool: &str, args: &Value, ctx: &crate::Context) -> Option<String> {
    let said = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match tool {
        "edit_file" => {
            let listed = args.get("edits").and_then(Value::as_array).into_iter().flatten();
            std::iter::once(args).chain(listed).find_map(|e| {
                let new = said(e, "new_string");
                marker_refused(&new, &said(e, "old_string"))
            })
        }
        // A cell is replaced whole: with the line left out, the secret would be gone from the file.
        crate::notebook::NAME => {
            marker_refused(&crate::notebook::source_of(args), &said(args, "old_string"))?;
            Some("Not done: the source holds a mark that stands where Code Arena hid a secret from you. Written, it would take the secret's place. To keep the secret, change the cell's other lines with edit_file, one part at a time, or have the code read the value from its file or variable.".into())
        }
        "write_file" => {
            let new = said(args, "content");
            marker_refused(&new, "")?;
            let old = match args.get("append").and_then(Value::as_bool) {
                Some(true) => None,
                _ => ctx.workspace.resolve(&said(args, "path")).ok().and_then(|p| crate::files::text_now(&p)),
            };
            marker_refused(&new, &old.unwrap_or_default())
        }
        _ => None,
    }
}

/// As [`marker_refused`], for any string within a call's arguments (a command, a program, a server's edit).
pub fn marker_in_arguments(args: &Value) -> Option<String> {
    match args {
        Value::String(s) => marker_refused(s, ""),
        Value::Array(a) => a.iter().find_map(marker_in_arguments),
        Value::Object(o) => o.values().find_map(marker_in_arguments),
        _ => None,
    }
}

/// What may follow the text given: more of it, nothing, or a part that was cut off and is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    More,
    Whole,
    Cut,
}

/// The bytes a token is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Letters and digits.
    Alnum,
    /// And `_`.
    Word,
    /// And `-`.
    Dash,
    /// And `.`.
    Dots,
    /// And what base64 and an address's own characters add.
    Value,
}

impl Class {
    fn has(self, b: u8) -> bool {
        b.is_ascii_alphanumeric()
            || match self {
                Class::Alnum => false,
                Class::Word => b == b'_',
                Class::Dash => matches!(b, b'_' | b'-'),
                Class::Dots => matches!(b, b'_' | b'-' | b'.'),
                Class::Value => matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=' | b'~'),
            }
    }
}

/// What besides its start and its length tells a token from a name that begins as one.
#[derive(Debug, Clone, Copy)]
enum Rule {
    /// It holds a stretch of letters and digits this long that reads as made at random.
    Stretch(usize),
    /// So, or it is long and mixed all through: one with `-` and `_` of its own may have no such stretch.
    Long(usize),
    /// Small and capital letters and digits, mixed all through it (a token with `-` and `_` of its own).
    Mixed,
    /// Capitals and digits alone, of many kinds.
    Capitals,
}

struct Shape {
    start: &'static str,
    kind: &'static str,
    class: Class,
    /// The length after the start: at least, and at most (a longer run is then another thing).
    least: usize,
    most: usize,
    rule: Rule,
}

const fn shape(start: &'static str, kind: &'static str, class: Class, least: usize, rule: Rule) -> Shape {
    Shape { start, kind, class, least, most: usize::MAX, rule }
}

/// The tokens known by how they start.
const SHAPES: &[Shape] = &[
    shape("ghp_", GITHUB, Class::Alnum, 30, Rule::Stretch(30)),
    shape("gho_", GITHUB, Class::Alnum, 30, Rule::Stretch(30)),
    shape("ghu_", GITHUB, Class::Alnum, 30, Rule::Stretch(30)),
    shape("ghs_", GITHUB, Class::Alnum, 30, Rule::Stretch(30)),
    shape("ghr_", GITHUB, Class::Alnum, 30, Rule::Stretch(30)),
    shape("github_pat_", GITHUB, Class::Word, 50, Rule::Stretch(20)),
    shape("glpat-", GITLAB, Class::Dots, 20, Rule::Mixed),
    shape("glrt-", GITLAB, Class::Dots, 20, Rule::Mixed),
    shape("gldt-", GITLAB, Class::Dots, 20, Rule::Mixed),
    shape("glptt-", GITLAB, Class::Dots, 20, Rule::Mixed),
    shape("glsoat-", GITLAB, Class::Dots, 20, Rule::Mixed),
    shape("xoxa-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xoxb-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xoxe-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xoxp-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xoxr-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xoxs-", SLACK, Class::Dash, 20, Rule::Stretch(20)),
    shape("xapp-", SLACK, Class::Dash, 40, Rule::Stretch(20)),
    Shape { start: "AKIA", kind: AWS, class: Class::Dash, least: 16, most: 16, rule: Rule::Capitals },
    Shape { start: "ASIA", kind: AWS, class: Class::Dash, least: 16, most: 16, rule: Rule::Capitals },
    Shape { start: "AIza", kind: GOOGLE, class: Class::Dash, least: 35, most: 35, rule: Rule::Mixed },
    shape("GOCSPX-", GOOGLE, Class::Dash, 24, Rule::Mixed),
    shape("ya29.", GOOGLE, Class::Dots, 40, Rule::Mixed),
    shape("sk-", API_KEY, Class::Dash, 20, Rule::Long(20)),
    shape("sk_live_", API_KEY, Class::Alnum, 20, Rule::Stretch(20)),
    shape("rk_live_", API_KEY, Class::Alnum, 20, Rule::Stretch(20)),
    shape("whsec_", API_KEY, Class::Value, 24, Rule::Mixed),
    shape("hf_", ACCESS, Class::Alnum, 30, Rule::Stretch(30)),
    shape("gsk_", API_KEY, Class::Alnum, 40, Rule::Stretch(40)),
    shape("SG.", API_KEY, Class::Dots, 60, Rule::Mixed),
    shape("npm_", ACCESS, Class::Alnum, 36, Rule::Stretch(36)),
    shape("pypi-", ACCESS, Class::Dash, 60, Rule::Long(20)),
    shape("dop_v1_", ACCESS, Class::Alnum, 64, Rule::Stretch(64)),
    shape("dckr_pat_", ACCESS, Class::Dash, 27, Rule::Mixed),
    shape("shpat_", ACCESS, Class::Alnum, 32, Rule::Stretch(32)),
    shape("shpss_", ACCESS, Class::Alnum, 32, Rule::Stretch(32)),
    shape("lin_api_", API_KEY, Class::Alnum, 40, Rule::Stretch(40)),
    shape("hvs.", ACCESS, Class::Dash, 24, Rule::Mixed),
    Shape {
        start: "AGE-SECRET-KEY-1",
        kind: PRIVATE_KEY,
        class: Class::Dash,
        least: 58,
        most: 58,
        rule: Rule::Capitals,
    },
];

/// The names whose value is a secret, by how they end (letters and digits alone, in lower case).
const NAMES: &[&str] =
    &["password", "passwd", "secret", "token", "apikey", "secretkey", "accesskey", "accountkey", "authkey"];
/// And those that end so and hold none: a page's place in a list, which the next call gives back.
const NOT_NAMES: &[&str] = &["pagetoken", "nexttoken", "continuationtoken", "synctoken", "starttoken"];

/// A secret found: where, and its kind. `open`: it went on to the end of what is there, and more of it may come.
#[derive(Debug, Clone, Copy)]
struct Hit {
    start: usize,
    end: usize,
    kind: &'static str,
    open: Option<Class>,
}

/// What a text that ends within a possible secret waits for.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Wait {
    #[default]
    Nothing,
    /// A few bytes more: its start is not whole.
    Few,
    /// The end of a run.
    Run(Class),
    /// The end of a private key's block.
    Block,
}

enum Look {
    No,
    Wait(Wait),
    Hit(Hit),
}

#[derive(Default)]
struct Scan {
    hits: Vec<Hit>,
    /// Up to where the text is settled: what is after it may begin a secret.
    settled: usize,
    wait: Wait,
}

/// The runs measured last, one for each class: a run is measured once, however many tokens seem to begin in it.
#[derive(Default)]
struct Runs([(usize, usize); 5]);

impl Runs {
    fn end(&mut self, buf: &[u8], from: usize, class: Class) -> usize {
        let known = &mut self.0[class as usize];
        let mut k = from;
        while k < buf.len() {
            if (known.0..known.1).contains(&k) {
                k = known.1;
                break;
            }
            if !class.has(buf[k]) {
                break;
            }
            k += 1;
        }
        *known = (from, k);
        k
    }
}

/// The bytes a secret can begin at (or, for a value, the sign after its name).
const BEGINS: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < SHAPES.len() {
        t[SHAPES[i].start.as_bytes()[0] as usize] = true;
        i += 1;
    }
    // A signed token, `Bearer` and `Basic`, a block's dashes, a name's value and an address.
    let more = b"eBb-=:";
    i = 0;
    while i < more.len() {
        t[more[i] as usize] = true;
        i += 1;
    }
    t
};

fn scan(buf: &[u8], from: usize, end: End) -> Scan {
    let (mut s, mut runs) = (Scan::default(), Runs::default());
    let mut i = from;
    while i < buf.len() {
        if !BEGINS[usize::from(buf[i])] {
            i += 1;
            continue;
        }
        match look(buf, i, end, &mut runs) {
            Look::No => i += 1,
            Look::Hit(h) => {
                i = h.end.max(i + 1);
                s.hits.push(h);
            }
            Look::Wait(w) => {
                s.wait = w;
                break;
            }
        }
    }
    s.settled = i;
    s
}

fn look(buf: &[u8], i: usize, end: End, runs: &mut Runs) -> Look {
    match buf[i] {
        b'-' => block(buf, i, end),
        b'=' => value(buf, i, end, runs),
        b':' if buf[i + 1..].starts_with(b"//") => address(buf, i, end),
        b':' if end == End::More && b"//".starts_with(&buf[i + 1..]) => Look::Wait(Wait::Few),
        b':' => value(buf, i, end, runs),
        _ if !begins_a_word(buf, i) => Look::No,
        b'e' if end == End::More && b"eyJ".starts_with(&buf[i..]) && buf.len() - i < 3 => Look::Wait(Wait::Few),
        b'e' if buf[i..].starts_with(b"eyJ") => signed(buf, i, end, runs),
        b'b' | b'B' => header(buf, i, end, runs),
        _ => token(buf, i, end, runs),
    }
}

/// Whether a token can begin here: not within a word (`task-queue` holds `sk-`), but after an escape of a JSON text
/// or of an address (`\nghp_…`, `%3Dghp_…`), or a terminal's colour; and not within a long run of base64.
fn begins_a_word(buf: &[u8], i: usize) -> bool {
    let Some(p) = i.checked_sub(1).map(|p| buf[p]) else { return true };
    if matches!(p, b'+' | b'/' | b'-') {
        let back = &buf[i.saturating_sub(64)..i];
        return back.len() < 64 || !back.iter().all(|b| Class::Value.has(*b) && !matches!(b, b'.' | b'_' | b'~'));
    }
    if !Class::Word.has(p) {
        return true;
    }
    let before = &buf[i.saturating_sub(12)..i];
    match before {
        [.., b'\\', b'n' | b'r' | b't'] => true,
        [.., b'%', a, b] => a.is_ascii_hexdigit() && b.is_ascii_hexdigit(),
        [.., b'm'] => before.iter().rposition(|b| *b == 0x1b).is_some_and(|e| {
            before[e + 1..].first() == Some(&b'[')
                && before[e + 2..before.len() - 1].iter().all(|b| b.is_ascii_digit() || *b == b';')
        }),
        _ => false,
    }
}

/// A token known by its start.
fn token(buf: &[u8], i: usize, end: End, runs: &mut Runs) -> Look {
    let rest = &buf[i..];
    let Some(s) = SHAPES.iter().find(|s| rest.starts_with(s.start.as_bytes())) else {
        let partly = end == End::More && SHAPES.iter().any(|s| s.start.as_bytes().starts_with(rest));
        return if partly { Look::Wait(Wait::Few) } else { Look::No };
    };
    let from = i + s.start.len();
    let mut to = runs.end(buf, from, s.class);
    let open = to == buf.len();
    if open && end == End::More && to - i < HOLD {
        return Look::Wait(Wait::Run(s.class));
    }
    // A sentence's own dot is not the token's. (A dash is: one made at random may end in it.)
    while to > from && buf[to - 1] == b'.' {
        to -= 1;
    }
    let run = &buf[from..to];
    let judged = &run[..run.len().min(JUDGED)];
    let whole = (s.least..=s.most).contains(&run.len()) && s.rule.holds(judged);
    // The first part of one whose end was cut off: enough of it to be no name.
    let part = open && end == End::Cut && run.len() < s.least && run.len() >= 8 && mixed(run, 2, 5);
    if whole || part {
        return Look::Hit(Hit { start: i, end: to, kind: s.kind, open: open.then_some(s.class) });
    }
    Look::No
}

/// How many of small letters, capitals and digits it holds.
fn kinds_of(run: &[u8]) -> usize {
    let any = |is: fn(&u8) -> bool| usize::from(run.iter().any(is));
    any(u8::is_ascii_lowercase) + any(u8::is_ascii_uppercase) + any(u8::is_ascii_digit)
}

impl Rule {
    fn holds(self, run: &[u8]) -> bool {
        match self {
            Rule::Stretch(n) => run.split(|b| !b.is_ascii_alphanumeric()).any(|s| s.len() >= n && random(s, 2, 5)),
            Rule::Mixed => {
                let plain: Vec<u8> = run.iter().copied().filter(u8::is_ascii_alphanumeric).collect();
                // One with no digit by chance: its letters change more often than a name's do.
                (random(&plain, 3, 4) || random(&plain, 2, 2)) && !made_up(run) && !words(run)
            }
            Rule::Long(n) => Rule::Stretch(n).holds(run) || (run.len() >= 40 && Rule::Mixed.holds(run)),
            Rule::Capitals => {
                run.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    && distinct(run) >= 8
                    && !in_order(run)
                    && !made_up(run)
            }
        }
    }
}

/// Words joined by signs (`My-Token-For-CI-2024`) are a name, however their letters are: each part is in one kind of
/// letter, or begins with a capital, or ends in digits.
fn words(run: &[u8]) -> bool {
    let mut parts = 0;
    run.split(|b| !b.is_ascii_alphanumeric()).filter(|p| !p.is_empty()).all(|p| {
        parts += 1;
        changes(p) <= 1 + usize::from(p[0].is_ascii_uppercase())
    }) && parts > 3
}

/// How often it changes between small letters, capitals and digits.
fn changes(s: &[u8]) -> usize {
    let kind = |b: &u8| if b.is_ascii_digit() { 0 } else { 1 + usize::from(b.is_ascii_uppercase()) };
    s.windows(2).filter(|w| kind(&w[0]) != kind(&w[1])).count()
}

/// Whether letters and digits read as made at random: `kinds` of small letters, capitals and digits, which change from
/// one to another at least once in `per` characters (a name's words do so far less), many different ones, none of them
/// in the order of the alphabet, and no word that says the key is made up.
fn random(s: &[u8], kinds: usize, per: usize) -> bool {
    mixed(s, kinds, per) && distinct(s) >= 8
}

/// As [`random`], but for how many different ones there are: for a part of a token.
fn mixed(s: &[u8], kinds: usize, per: usize) -> bool {
    kinds_of(s) >= kinds && changes(s) * per >= s.len() && !in_order(s) && !made_up(s)
}

fn distinct(s: &[u8]) -> usize {
    let mut seen = [false; 256];
    s.iter().filter(|b| !std::mem::replace(&mut seen[usize::from(**b)], true)).count()
}

/// Seven in the order of the alphabet or the digits (`abcdefg`), or alike, side by side or by turns (`a1b2c3d4…`).
fn in_order(s: &[u8]) -> bool {
    [1, 2].iter().any(|step| {
        let (mut up, mut same) = (0, 0);
        (*step..s.len()).any(|i| {
            up = if s[i] == s[i - step].wrapping_add(1) { up + 1 } else { 0 };
            same = if s[i] == s[i - step] { same + 1 } else { 0 };
            up >= 6 || same >= 6
        })
    })
}

/// A word that says it is no real one.
fn made_up(s: &[u8]) -> bool {
    const WORDS: &[&[u8]] =
        &[b"example", b"placeholder", b"your", b"fake", b"dummy", b"sample", b"changeme", b"notreal", b"xxxxx"];
    WORDS.iter().any(|w| s.windows(w.len()).any(|x| x.eq_ignore_ascii_case(w)))
}

/// A JSON Web Token: a header and a claim, both JSON in base64, and a signature.
fn signed(buf: &[u8], i: usize, end: End, runs: &mut Runs) -> Look {
    let mut to = runs.end(buf, i, Class::Dots);
    let open = to == buf.len();
    let more = open && end == End::More;
    if more && to - i < HOLD {
        return Look::Wait(Wait::Run(Class::Dots));
    }
    while to > i && buf[to - 1] == b'.' {
        to -= 1;
    }
    // Its header is short, and only so much of its claim is read: a run with no dot in its place is no such token.
    let run = &buf[i..to.min(i + 2 * HOLD)];
    let json = |p: &[u8]| p.len() >= 10 && p.starts_with(b"eyJ");
    let Some(dot) = memchr::memchr(b'.', &run[..run.len().min(1024)]).filter(|d| json(&run[..*d])) else {
        return Look::No;
    };
    let rest = &run[dot + 1..];
    let (claim, sign) = match memchr::memchr(b'.', rest) {
        Some(d) => (&rest[..d], Some(&rest[d + 1..])),
        None => (rest, None),
    };
    let cut = (open && end != End::Whole) || run.len() == 2 * HOLD;
    if json(claim) && (cut || sign.is_some_and(|s| s.len() >= 16)) && distinct(&run[..run.len().min(JUDGED)]) >= 12 {
        return Look::Hit(Hit { start: i, end: to, kind: SIGNED, open: open.then_some(Class::Dots) });
    }
    Look::No
}

/// `Bearer TOKEN`, and `Basic` with a name and a password in base64: the word stays.
fn header(buf: &[u8], i: usize, end: End, runs: &mut Runs) -> Look {
    let rest = &buf[i..];
    let begins = |w: &[u8]| rest.get(..w.len()).is_some_and(|r| r.eq_ignore_ascii_case(w));
    let partly = |w: &[u8]| rest.len() < w.len() && w[..rest.len()].eq_ignore_ascii_case(rest);
    let (word, bearer) = match () {
        () if begins(b"bearer ") => (7, true),
        () if begins(b"basic ") => (6, false),
        () if end == End::More && (partly(b"bearer ") || partly(b"basic ")) => return Look::Wait(Wait::Few),
        () => return Look::No,
    };
    let from = i + word + rest[word..].iter().take(4).take_while(|b| **b == b' ').count();
    let to = runs.end(buf, from, Class::Value);
    let open = to == buf.len();
    if open && end == End::More && to - i < HOLD {
        return Look::Wait(Wait::Run(Class::Value));
    }
    let run = &buf[from..to];
    let hit = |kind| Look::Hit(Hit { start: from, end: to, kind, open: open.then_some(Class::Value) });
    if bearer {
        // One of a known shape says its own kind; a signed one too.
        for k in [token(buf, from, end, runs), signed_at(buf, from, end, runs)] {
            if matches!(k, Look::Hit(_)) {
                return k;
            }
        }
        let judged = &run[..run.len().min(JUDGED)];
        let part = open && end == End::Cut && run.len() >= 8 && random(judged, 2, 5);
        if part || (run.len() >= 20 && Rule::Long(16).holds(judged)) {
            return hit(ACCESS);
        }
    } else if (8..=1024).contains(&run.len())
        && let Ok(said) = base64::engine::general_purpose::STANDARD.decode(run)
        && said.iter().position(|b| *b == b':').is_some_and(|c| c > 0 && c + 1 < said.len())
        && said.iter().all(|b| (0x20..0x7f).contains(b))
    {
        return hit(PASSWORD);
    }
    Look::No
}

fn signed_at(buf: &[u8], at: usize, end: End, runs: &mut Runs) -> Look {
    if buf[at..].starts_with(b"eyJ") { signed(buf, at, end, runs) } else { Look::No }
}

/// The password of an address (`postgres://user:PASSWORD@host`): not one of this machine's, nor an example's.
fn address(buf: &[u8], i: usize, end: End) -> Look {
    const MOST: usize = 256;
    if i == 0 || !buf[i - 1].is_ascii_alphanumeric() {
        return Look::No;
    }
    let from = i + 3;
    let stops = |b: &u8| b.is_ascii_whitespace() || b"/@\"'`<>?#\\,;(){}[]$*|".contains(b);
    let said = &buf[from..buf.len().min(from + MOST)];
    let Some(at) = said.iter().position(stops) else {
        return if end == End::More && said.len() < MOST { Look::Wait(Wait::Few) } else { Look::No };
    };
    if said[at] != b'@' {
        return Look::No;
    }
    let Some(colon) = said[..at].iter().position(|b| *b == b':') else { return Look::No };
    // The host decides, so enough of it is waited for.
    let host = &buf[from + at + 1..];
    if end == End::More && host.len() < 64 && !host.iter().any(|b| stops(b) || *b == b':') {
        return Look::Wait(Wait::Few);
    }
    let host = &host[..host.iter().take(64).position(|b| stops(b) || *b == b':').unwrap_or(host.len().min(64))];
    let own = [&b"localhost"[..], b"127.", b"0.0.0.0", b"example."].iter().any(|h| host.starts_with(h))
        || [&b".example"[..], b".example.com", b".example.org", b".test", b".invalid", b".local"]
            .iter()
            .any(|h| host.ends_with(h));
    let word = &said[colon + 1..at];
    // `%40` is one character.
    let long = word.len() - 2 * word.iter().filter(|b| **b == b'%').count().min(word.len() / 3);
    if own || long < 8 || kinds_of(word) < 2 || distinct(word) < 5 || in_order(word) || made_up(word) {
        return Look::No;
    }
    Look::Hit(Hit { start: from + colon + 1, end: from + at, kind: PASSWORD, open: None })
}

/// The value after a secret's name (`AWS_SECRET_ACCESS_KEY=…`, `"client_secret": "…"`), where it reads as made at
/// random: a word, a path, a number, a hash in hex and code are no such value.
fn value(buf: &[u8], i: usize, end: End, runs: &mut Runs) -> Look {
    // `==`, `=>`, `::` are code.
    if matches!(buf.get(i + 1), Some(b'=' | b'>' | b':')) || i == 0 || matches!(buf[i - 1], b'=' | b'!' | b':') {
        return Look::No;
    }
    let mut n = i;
    let floor = i.saturating_sub(4);
    while n > floor && matches!(buf[n - 1], b' ' | b'"' | b'\'' | b'\\') {
        n -= 1;
    }
    let mut name = [0u8; 20];
    let mut len = 0;
    // Backwards, its letters and digits alone.
    for b in buf[n.saturating_sub(40)..n].iter().rev() {
        if !Class::Dash.has(*b) || len == name.len() {
            break;
        }
        if b.is_ascii_alphanumeric() {
            name[len] = b.to_ascii_lowercase();
            len += 1;
        }
    }
    let ends = |w: &&str| w.len() <= len && w.bytes().rev().eq(name[..w.len()].iter().copied());
    if !NAMES.iter().any(ends) || NOT_NAMES.iter().any(ends) {
        return Look::No;
    }
    let from = i + 1 + buf[i + 1..].iter().take(4).take_while(|b| matches!(b, b' ' | b'"' | b'\'' | b'\\')).count();
    let to = runs.end(buf, from, Class::Value);
    let open = to == buf.len();
    if open && end == End::More && to - i < HOLD {
        return Look::Wait(Wait::Run(Class::Value));
    }
    // One of a known shape says its own kind, when it is come to.
    if matches!(token(buf, from, end, runs), Look::Hit(_)) || matches!(signed_at(buf, from, end, runs), Look::Hit(_)) {
        return Look::No;
    }
    let run = &buf[from..to];
    // Words in base64 that say themselves it is made up, as a fixture's may be.
    let made_up_words = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(judged_text(run))
        .is_ok_and(|w| w.iter().all(|b| (0x20..0x7f).contains(b)) && (made_up(&w) || in_order(&w)));
    let ended =
        open || buf[to].is_ascii_whitespace() || b"\"'`,;)}]&\\|".contains(&buf[to]) || buf[to..].starts_with(b"</");
    let judged = &run[..run.len().min(JUDGED)];
    let mut stretches = judged.split(|b| !b.is_ascii_alphanumeric());
    let random = stretches.any(|s| s.len() >= 16 && random(s, 3, 3)) || {
        // A cloud's secret key is 40 characters of base64, whose own signs may leave no such stretch.
        run.len() == 40 && ends(&"secretaccesskey") && Rule::Mixed.holds(run)
    };
    if ended && !made_up_words && run.len() >= 20 && random {
        return Look::Hit(Hit { start: from, end: to, kind: NAMED, open: open.then_some(Class::Value) });
    }
    Look::No
}

/// So much of a run as is judged, in whole groups of base64, without its padding.
fn judged_text(run: &[u8]) -> &[u8] {
    let run = &run[..run.len().min(JUDGED)];
    &run[..run.iter().position(|b| *b == b'=').unwrap_or(run.len())]
}

/// A private key's block, from its first line to its last, however its lines are led (a number, a file's name, a
/// diff's sign) or joined (`\n` written out). One line of its body at least must be there: the first line alone is what
/// code that knows of keys holds.
fn block(buf: &[u8], i: usize, end: End) -> Look {
    const HEAD: &[u8] = b"-----BEGIN ";
    const FOOT: &[u8] = b"-----END ";
    /// What may stand between two lines of a body: their leads.
    const BETWEEN: usize = 240;
    /// And before its first, where the block has headers of its own (`Proc-Type: 4,ENCRYPTED`), each with its lead.
    const HEADERS: usize = 1024;
    let rest = &buf[i..];
    let wait = |w| if end == End::More { Look::Wait(w) } else { Look::No };
    if !rest.starts_with(HEAD) {
        return if HEAD.starts_with(rest) { wait(Wait::Few) } else { Look::No };
    }
    let line = &rest[HEAD.len()..rest.len().min(HEAD.len() + 64)];
    let Some(dashes) = line.windows(5).position(|w| w == b"-----") else {
        return if line.len() < 64 { wait(Wait::Few) } else { Look::No };
    };
    if !line[..dashes].windows(11).any(|w| w == b"PRIVATE KEY") {
        return Look::No;
    }
    let base64 = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    let body = i + HEAD.len() + dashes + 5;
    let most = buf.len().min(body + BLOCK);
    let (mut k, mut last, mut begun, mut between) = (body, body, false, 0);
    let mut foot = None;
    let near = &buf[body..buf.len().min(body + 2 * BETWEEN)];
    let before = if near.windows(10).any(|w| w == b"Proc-Type:") { HEADERS } else { BETWEEN };
    let room = |begun| if begun { BETWEEN } else { before };
    while k < most && between <= room(begun) {
        let b = buf[k];
        if b == b'-' && buf[k..].starts_with(FOOT) {
            let line = &buf[k + FOOT.len()..buf.len().min(k + FOOT.len() + 64)];
            match line.windows(5).position(|w| w == b"-----") {
                Some(d) => foot = Some(k + FOOT.len() + d + 5),
                None if line.len() < 64 && end == End::More => return Look::Wait(Wait::Block),
                None => foot = Some(k),
            }
            break;
        }
        if b == b'-' && buf[k..].starts_with(HEAD) {
            break;
        }
        if !base64(b) {
            // `\n` written out is an end of a line, not an `n` that begins the next.
            let escape = b == b'\\' && matches!(buf.get(k + 1), Some(b'n' | b'r' | b't'));
            k += if escape { 2 } else { 1 };
            between += 1;
            continue;
        }
        let from = k;
        while k < most && base64(buf[k]) {
            k += 1;
        }
        let run = &buf[from..k];
        // A line of the body: long, or the last one of a body begun. (A shorter one before the block's last line goes
        // with it.)
        let made = || {
            let plain: Vec<u8> = run.iter().take(JUDGED).copied().filter(u8::is_ascii_alphanumeric).collect();
            random(&plain, 3, 3)
        };
        if (begun && (run.len() >= 32 || run.ends_with(b"="))) || (run.len() >= 32 && made()) {
            (last, between, begun) = (k, 0, true);
        } else {
            between += run.len();
        }
    }
    let ran_out = k >= buf.len() && between <= room(begun) && foot.is_none();
    if ran_out && end == End::More {
        return Look::Wait(Wait::Block);
    }
    if begun && !(ran_out && end == End::Cut) {
        return Look::Hit(Hit { start: i, end: foot.unwrap_or(last), kind: PRIVATE_KEY, open: None });
    }
    // Cut within its body: all that is there of it goes.
    if ran_out && end == End::Cut && k > body {
        return Look::Hit(Hit { start: i, end: k, kind: PRIVATE_KEY, open: None });
    }
    Look::No
}

/// Hides the secrets of an output that comes in pieces, wherever a piece ends: what may be the beginning of one is held
/// back until the next piece (or the end) says what it is. One stream each for a command's stdout and stderr, whose
/// pieces come between one another.
#[derive(Debug, Default)]
pub struct Stream {
    on: bool,
    /// A little of what was given already, then what is held back.
    buf: Vec<u8>,
    /// Where what is held back begins.
    at: usize,
    wait: Wait,
    /// How long `buf` was when it was last looked at.
    seen: usize,
    /// A secret whose marker is given and whose rest still comes.
    within: Option<Class>,
}

impl Stream {
    /// What may be shown and kept now.
    pub fn push(&mut self, mut piece: &[u8]) -> Vec<u8> {
        if !self.on {
            return piece.to_vec();
        }
        if let Some(c) = self.within {
            let rest = piece.iter().position(|b| !c.has(*b)).unwrap_or(piece.len());
            piece = &piece[rest..];
            if piece.is_empty() {
                return vec![];
            }
            self.within = None;
        }
        self.buf.extend_from_slice(piece);
        // A run or a block that this piece does not end is not looked through again for each piece.
        let held = self.buf.len() - self.at;
        let same = match self.wait {
            Wait::Run(c) => held < HOLD && piece.iter().all(|b| c.has(*b)),
            Wait::Block => held < BLOCK && (self.buf.len() - self.seen) * 2 < held && !piece.contains(&b'-'),
            Wait::Few | Wait::Nothing => false,
        };
        if same { vec![] } else { self.settle(End::More) }
    }

    /// The rest, at the output's end. `cut`: it was stopped, not ended, so a token's first part may be the last of it.
    pub fn finish(&mut self, cut: bool) -> Vec<u8> {
        self.settle(if cut { End::Cut } else { End::Whole })
    }

    fn settle(&mut self, end: End) -> Vec<u8> {
        let mut s = scan(&self.buf, self.at, end);
        // A token past what is held back: the rest of it is dropped as it comes. A dot or a dash that ends what is
        // there of it is the token's too, not a sentence's, nor the beginning of a key's block to wait for.
        let within = s.hits.last().and_then(|h| h.open).filter(|_| end == End::More);
        let settled = if within.is_some() { self.buf.len() } else { s.settled };
        if within.is_some() {
            s.wait = Wait::Nothing;
            if let Some(h) = s.hits.last_mut() {
                h.end = settled;
            }
        }
        let mut out = Vec::with_capacity(settled.saturating_sub(self.at));
        let mut at = self.at;
        for h in &s.hits {
            out.extend_from_slice(&self.buf[at..h.start]);
            out.extend_from_slice(marker(h.kind).as_bytes());
            at = h.end;
        }
        out.extend_from_slice(&self.buf[at..settled]);
        self.wait = s.wait;
        self.within = within;
        let keep = settled.saturating_sub(BACK);
        self.buf.drain(..keep);
        self.at = settled - keep;
        self.seen = self.buf.len();
        out
    }
}

#[cfg(test)]
mod tests;
