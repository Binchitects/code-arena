//! The model's window: how full the next request is, measured from the gateway's own counts; what fills it, and
//! how it is freed before anything is summarized: big results kept aside, used results condensed, old ones
//! cleared; then the older part of the conversation summarized.

use ca_llm::{Message, Role, ToolDef};

/// Where a session stands against its model's window.
#[derive(Debug, Clone)]
pub struct Window {
    /// The model's window, in tokens.
    pub size: u64,
    /// Kept free for the answer: the model's longest answer, at most an eighth of the window.
    pub reserve: u64,
    /// Compacts when the next request passes this share of the window (percent); `None`: only when it would not fit.
    pub compact_at: Option<u64>,
    /// What a compaction keeps whole, as a share of the window (percent).
    pub target: u64,
    /// Characters per token, learned from the gateway's counts.
    pub chars_per_token: f64,
    /// Earlier results are cleared until the request is under this share of the threshold (percent), and, where it is
    /// lower than [`CLEAR_AT`], as soon as the request is over it.
    pub clear_at: u64,
}

impl Default for Window {
    fn default() -> Self {
        Window {
            size: 32_768,
            reserve: 4_096,
            compact_at: Some(80),
            target: 25,
            chars_per_token: 3.5,
            clear_at: CLEAR_AT,
        }
    }
}

/// How far earlier results are cleared when nobody says: to this percent of the threshold.
pub const CLEAR_AT: u64 = 85;
/// A compaction keeps at most this share of the room above the prefix (percent), and its summary this share.
const KEPT_OF_ROOM: u64 = 45;
const SUMMARY_OF_ROOM: u64 = 20;
/// A compaction always keeps this many tokens: the person's last message, when it is short.
const KEPT_FLOOR: u64 = 128;
/// A summary may always take this many tokens.
const SUMMARY_FLOOR: u64 = 512;
/// A prefix over this share of the window (percent) is said so once.
const HEAVY_PREFIX: u64 = 60;
/// After a compaction that left the request over the threshold, the next waits until the request has grown by this
/// share of the window (percent).
const GROWTH_BEFORE_AGAIN: u64 = 10;

/// What a compaction keeps and writes, in tokens (see [`Window::budgets`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    pub kept: u64,
    pub summary: u64,
}

/// What one turn knows of its own compactions: not kept with the agent, since a turn is where a prefix that cannot
/// shrink would loop.
#[derive(Debug, Default, Clone)]
pub(crate) struct Pressure {
    /// The request after a compaction that left it over the threshold: the next compaction waits for growth.
    pub still_over: Option<u64>,
    /// The turn said that the prefix takes most of the window, or all of it.
    pub said_heavy: bool,
    pub said_over: bool,
}

impl Pressure {
    /// Whether a request of `used` tokens may be compacted: not before it grew by a tenth of the window past where
    /// the last compaction left it over the threshold.
    pub fn may_compact(&self, window: &Window, used: u64) -> bool {
        self.still_over.is_none_or(|after| used >= after + window.size * GROWTH_BEFORE_AGAIN / 100)
    }

    /// A compaction ended with the request at `used` tokens.
    pub fn compacted(&mut self, window: &Window, used: u64) {
        self.still_over = (used > window.threshold()).then_some(used);
    }
}

/// A picture counts as this many characters (about a thousand tokens), as the web chat counts one.
pub const PICTURE_CHARS: usize = 3_500;

impl Window {
    pub fn new(size: Option<u64>, max_output: Option<u64>, compact_at: Option<u64>, target: u64) -> Self {
        let size = size.filter(|s| *s > 0).unwrap_or(32_768);
        let reserve = max_output.unwrap_or(4_096).min(size / 8).max(256);
        Window { size, reserve, compact_at, target: target.clamp(5, 85), chars_per_token: 3.5, clear_at: CLEAR_AT }
    }

    /// The most the next request may hold: the window less the room for the answer.
    pub fn limit(&self) -> u64 {
        self.size.saturating_sub(self.reserve)
    }

    /// `agent.clearAt`: a share of the threshold, from 20 to 95 percent.
    pub fn clearing_at(mut self, percent: i64) -> Self {
        self.clear_at = percent.clamp(20, 95) as u64;
        self
    }

    /// Whether earlier results are cleared at `used` tokens though nothing presses yet: only where the setting is
    /// lower than it is by default.
    pub fn clears_early(&self, used: u64) -> bool {
        self.clear_at < CLEAR_AT && used * 100 > self.threshold() * self.clear_at
    }

    /// Where it compacts, in tokens: the share set of the active model's own window (80% of 200K is 160K, of 1M
    /// 800K), within what a request may hold. No fixed ceiling.
    pub fn threshold(&self) -> u64 {
        match self.compact_at {
            Some(p) => (self.size * p / 100).min(self.limit()),
            None => self.limit(),
        }
    }

    /// The room the conversation has above the fixed prefix (the instructions and the tools' definitions), in
    /// tokens: what a request may hold, less the prefix.
    pub fn room(&self, prefix: u64) -> u64 {
        self.limit().saturating_sub(prefix)
    }

    /// The prefix alone fills the window as far as a request may go: nothing can be summarized to make room.
    pub fn prefix_over(&self, prefix: u64) -> bool {
        prefix >= self.limit()
    }

    /// The prefix takes more than three fifths of the window.
    pub fn prefix_heavy(&self, prefix: u64) -> bool {
        prefix * 100 > self.size * HEAVY_PREFIX
    }

    /// What a compaction keeps whole and how long its summary may be, for a prefix of `prefix` tokens, sized from
    /// the room above it: the tail within the target share of the window and within [`KEPT_OF_ROOM`] percent of the
    /// room, the summary within the answer's reserve (1,024 to 8,192) and [`SUMMARY_OF_ROOM`] percent of the room
    /// (never under [`SUMMARY_FLOOR`]); and the tail less still where all three together (with the prefix) would
    /// pass the threshold. `None`: the prefix is at the limit, there is no room to size.
    pub fn budgets(&self, prefix: u64) -> Option<Budgets> {
        if self.prefix_over(prefix) {
            return None;
        }
        let room = self.room(prefix);
        let summary = self.reserve.clamp(1024, 8192).min(room * SUMMARY_OF_ROOM / 100).max(SUMMARY_FLOOR);
        let kept = (self.size * self.target / 100).min(room * KEPT_OF_ROOM / 100);
        let kept = kept.min(self.threshold().saturating_sub(prefix + summary)).max(KEPT_FLOOR);
        Some(Budgets { kept, summary })
    }

    /// What a window gives a result the model reads: a tenth of the window in characters, within 4,000 to 48,000.
    pub fn result_chars(&self) -> usize {
        ((self.size / 10) as f64 * self.chars_per_token).round().clamp(4_000.0, 48_000.0) as usize
    }

    /// What a message's files may take with it: a file at most twice a result's budget and an eighth of the window
    /// in characters, all of them 12 percent of it (as `(file, message)`).
    pub fn mention_chars(&self) -> (usize, usize) {
        let chars = |share: u64| (self.size * share / 100) as f64 * self.chars_per_token;
        (((chars(8) as usize).min(2 * self.result_chars())), chars(12) as usize)
    }

    pub fn tokens(&self, chars: usize) -> u64 {
        (chars as f64 / self.chars_per_token).ceil() as u64
    }

    /// The characters a token held in the last request, as the gateway counted it.
    pub fn learn(&mut self, chars: usize, prompt_tokens: u64) {
        if prompt_tokens > 100 && chars > 0 {
            self.chars_per_token = (chars as f64 / prompt_tokens as f64).clamp(1.2, 8.0);
        }
    }

    /// The window the engine itself holds, when it says it is smaller than the gateway does.
    pub fn engine_holds(&mut self, tokens: u64) {
        if tokens > 1000 && tokens < self.size {
            self.size = tokens;
            self.reserve = self.reserve.min(tokens / 8);
        }
    }
}

/// A summary within the tokens it may take: whole when it fits, else its first lines, whole lines, and a line that says
/// it was cut (an engine that ignores the limit on its answer would otherwise leave no room for what is kept).
pub fn summary_within(summary: String, tokens: u64, chars_per_token: f64) -> String {
    let most = (tokens as f64 * chars_per_token) as usize;
    if summary.len() <= most {
        return summary;
    }
    let mut end = most.min(summary.len());
    while !summary.is_char_boundary(end) {
        end -= 1;
    }
    let cut = summary[..end].rfind('\n').filter(|&i| i > most / 2).unwrap_or(end);
    format!("{}\n(The rest of this summary was cut to fit the window.)", &summary[..cut])
}

/// Tokens as people read them: 20k, 32.8k, 900.
pub fn short_tokens(n: u64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let k = n as f64 / 1000.0;
    if k >= 100.0 || (k - k.round()).abs() < 0.05 { format!("{k:.0}k") } else { format!("{k:.1}k") }
}

/// The characters one message brings to a request.
pub fn message_chars(m: &Message) -> usize {
    m.content.len()
        + m.tool_calls.iter().map(|c| c.name.len() + c.arguments.len() + 30).sum::<usize>()
        + 12
        + m.images.len() * PICTURE_CHARS
}

/// The characters a request holds: the system prompt, the messages and the tools' definitions.
pub fn request_chars(system: &str, history: &[Message], tools: &[ToolDef]) -> usize {
    system.len()
        + history.iter().map(message_chars).sum::<usize>()
        + tools.iter().map(|t| t.name.len() + t.description.len() + t.parameters.to_string().len() + 30).sum::<usize>()
}

/// What fills a request, by kind, in characters: for `/context` and the IDE's ring.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Breakdown {
    pub system: usize,
    pub tools: usize,
    pub you: usize,
    pub answers: usize,
    pub tool_results: usize,
    pub notes: usize,
    /// The biggest messages: (place in the history, role, characters, its start).
    pub biggest: Vec<(usize, &'static str, usize, String)>,
}

/// What fills the request, by kind, as text: for a tokenizer to count (the same kinds as [`breakdown`]).
pub fn kinds_text(system: &str, history: &[Message], notes: &[bool], tools: &[ToolDef]) -> [String; 6] {
    let mut k: [String; 6] = Default::default();
    k[0] = system.to_string();
    k[1] = tools.iter().map(|t| t.to_wire().to_string()).collect::<Vec<_>>().join("\n");
    for (i, m) in history.iter().enumerate() {
        let at = match m.role {
            ca_llm::Role::User if notes.get(i).copied().unwrap_or(false) => 5,
            ca_llm::Role::User | ca_llm::Role::System => 2,
            ca_llm::Role::Assistant => 3,
            ca_llm::Role::Tool => 4,
        };
        k[at].push_str(&m.content);
        for c in &m.tool_calls {
            k[at].push_str(&c.name);
            k[at].push_str(&c.arguments);
        }
        k[at].push('\n');
    }
    k
}

pub fn breakdown(system: &str, history: &[Message], notes: &[bool], tools: &[ToolDef]) -> Breakdown {
    let mut b = Breakdown {
        system: system.len(),
        tools: tools.iter().map(|t| t.name.len() + t.description.len() + t.parameters.to_string().len()).sum(),
        ..Default::default()
    };
    let mut sizes = Vec::new();
    for (i, m) in history.iter().enumerate() {
        let n = message_chars(m);
        let role = match m.role {
            _ if notes.get(i).copied().unwrap_or(false) => {
                b.notes += n;
                "note"
            }
            Role::User => {
                b.you += n;
                "you"
            }
            Role::Assistant => {
                b.answers += n;
                "answer"
            }
            Role::Tool => {
                b.tool_results += n;
                "tool result"
            }
            Role::System => {
                b.system += n;
                "system"
            }
        };
        sizes.push((i, role, n, m.content.chars().take(60).collect::<String>().replace('\n', " ")));
    }
    sizes.sort_by_key(|s| std::cmp::Reverse(s.2));
    sizes.truncate(5);
    b.biggest = sizes;
    b
}

/// One piece of what fills the request: its kind (the place in [`kinds_text`]'s order: instructions, tools, your
/// messages, answers, tool results, notes), what it is (a tool's name, a message's start), where it is in the
/// history (none for the instructions and the tools), and its characters.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub kind: usize,
    pub name: String,
    pub at: Option<usize>,
    pub chars: usize,
}

/// Every piece of the request, as [`breakdown`] counts them: the instructions, each tool's definition, each
/// message (a tool's result named by the call it answers).
pub fn pieces(system: &str, history: &[Message], notes: &[bool], tools: &[ToolDef]) -> Vec<Piece> {
    let mut out = vec![Piece { kind: 0, name: "The instructions".into(), at: None, chars: system.len() }];
    for t in tools {
        let chars = t.name.len() + t.description.len() + t.parameters.to_string().len();
        out.push(Piece { kind: 1, name: t.name.clone(), at: None, chars });
    }
    let mut called: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for (i, m) in history.iter().enumerate() {
        for c in &m.tool_calls {
            called.insert(c.id.as_str(), c.name.as_str());
        }
        let kind = match m.role {
            _ if notes.get(i).copied().unwrap_or(false) => 5,
            Role::User => 2,
            Role::Assistant => 3,
            Role::Tool => 4,
            Role::System => 0,
        };
        let start: String = m.content.chars().take(80).collect::<String>().replace('\n', " ");
        let name = match (kind, m.tool_call_id.as_deref().and_then(|id| called.get(id))) {
            (4, Some(tool)) => format!("{tool}: {start}"),
            (3, _) if start.trim().is_empty() && !m.tool_calls.is_empty() => {
                m.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
            }
            _ => start,
        };
        out.push(Piece { kind, name, at: Some(i), chars: message_chars(m) });
    }
    out
}

/// Words that mark a line worth keeping when a result is condensed.
const KEY_WORDS: &[&str] = &["error", "warning", "failed", "panicked", "exception", "traceback", "fatal", "fail:"];

/// How a used result begins once it is condensed.
pub(crate) const SUMMARISED: &str = "(Summarised";
/// How a result cleared from the window begins.
pub(crate) const CLEARED: &str = "(Cleared";
/// The line of a condensed result that names its handle, up to the handle.
const CONDENSED_KEPT: &str = "(It is kept whole as ";
/// A cleared result's line, up to its size, and from its size up to its handle.
const CLEARED_LINE: &str = "(Cleared to make room in the window: this result (";
const CLEARED_KEPT: &str = " characters) is kept as ";
/// A big result's view: the line that says how many of its lines are not shown, of how many, its size in bytes,
/// then its handle.
const VIEW_GAP: &str = "… ";
const VIEW_OF: &str = " of ";
const VIEW_NOT_SHOWN: &str = " lines not shown (";
const VIEW_ALL: &str = " characters in all";
const VIEW_FIRST: &str = ", of which the first ";
const VIEW_LAST: &str = " lines and the last ";
const VIEW_KEPT: &str = "). It is kept as ";
/// The most characters the line between a view's start and its end takes, with the newlines around it.
const VIEW_LINE_CHARS: usize = 340;
/// The most lines a view shows of a big result's start and of its end.
const VIEW_HEAD: usize = 80;
const VIEW_TAIL: usize = 40;

/// What follows a view's end when it lists the lines left out that look like errors.
const VIEW_ERRORS: &str = "Lines not shown that look like errors, by their numbers:";

/// A big result as the model reads it, within `most` characters: its start and its end, and how to read the rest by
/// its handle. With `errors` (a command's long output), the lines left out that look like errors follow, within a
/// fifth of `most`. Up to [`VIEW_HEAD`] lines of its start and [`VIEW_TAIL`] of its end where they fit; where they do
/// not, as many as fit, and the line between them says how many each is.
pub fn aside_view(text: &str, handle: &str, most: usize, errors: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let head = lines.len().min(VIEW_HEAD);
    let tail = lines.len().saturating_sub(head).min(VIEW_TAIL);
    let full = view_of(&lines, text.len(), handle, (head, tail), (300, errors.then_some(most / 5)), false);
    if full.chars().count() <= most {
        return full;
    }
    // The line between and, for a command, its error lines come first; the start has two thirds of what is left.
    let errors = errors.then_some(most / 5);
    let flagged = errors.is_some_and(|b| !ca_tools::text::command_error_lines(lines.iter().copied(), 1, b).is_empty());
    let apart = VIEW_LINE_CHARS + if flagged { most / 5 + VIEW_ERRORS.len() + 2 } else { 0 };
    let room = most.saturating_sub(apart);
    let cut = (room / 3).clamp(40, 300);
    let chars = |l: &&str| l.chars().take(cut).count() + 1;
    let fit = |at: &mut dyn Iterator<Item = &&str>, room: usize| {
        let (mut n, mut used) = (0, 0);
        for l in at {
            if used + chars(l) > room {
                break;
            }
            used += chars(l);
            n += 1;
        }
        (n, used)
    };
    let (head, used) = fit(&mut lines.iter().take(VIEW_HEAD), room * 2 / 3);
    let head = head.max(1).min(lines.len());
    let (tail, _) = fit(&mut lines[head..].iter().rev().take(VIEW_TAIL), room.saturating_sub(used));
    let tail = tail.max(1).min(lines.len() - head);
    view_of(&lines, text.len(), handle, (head, tail), (cut, errors), true)
}

/// A view of `head` lines of the start and `tail` of the end, each cut at `cut` characters; `counted`: the line
/// between says how many each is (fewer than [`VIEW_HEAD`] and [`VIEW_TAIL`] where there were that many).
fn view_of(
    lines: &[&str],
    bytes: usize,
    handle: &str,
    (head, tail): (usize, usize),
    (cut, errors): (usize, Option<usize>),
    counted: bool,
) -> String {
    let tail_at = lines.len() - tail;
    let shown = |v: &[&str]| v.iter().map(|l| l.chars().take(cut).collect::<String>()).collect::<Vec<_>>().join("\n");
    let not_shown = tail_at - head;
    // Nothing left out (its lines only cut): read on from its first line, whole.
    let from = if not_shown == 0 { 1 } else { head + 1 };
    let counts = if counted { format!("{VIEW_FIRST}{head}{VIEW_LAST}{tail}") } else { String::new() };
    let mut view = format!(
        "{}\n{VIEW_GAP}{not_shown}{VIEW_OF}{}{VIEW_NOT_SHOWN}{bytes}{VIEW_ALL}{counts}{VIEW_KEPT}{handle}: read_result {{\"id\":\"{handle}\",\"from\":{from},\"lines\":200}} reads on, and {{\"id\":\"{handle}\",\"find\":\"text\"}} gives the lines that hold some text.\n{}",
        shown(&lines[..head]),
        lines.len(),
        shown(&lines[tail_at..])
    );
    if let Some(budget) = errors {
        let flagged = ca_tools::text::command_error_lines(lines[head..tail_at].iter().copied(), head + 1, budget);
        if !flagged.is_empty() {
            view.push_str(&format!("\n{VIEW_ERRORS}\n{}", flagged.join("\n")));
        }
    }
    view
}

/// What the model reads of a result cleared from the window: how to read it again by its handle.
pub fn cleared(chars: usize, handle: Option<&str>) -> String {
    match handle {
        Some(h) => format!("{CLEARED_LINE}{chars}{CLEARED_KEPT}{h}. read_result {{\"id\":\"{h}\"}} reads it again.)"),
        None => format!("(Cleared to make room in the window: this result had {chars} characters.)"),
    }
}

const CLEARED_READ: &str = " to make room in the window: this read of ";
const CLEARED_READ_ON: &str = ". read_file {";

/// The lines a [`cleared_read`] line says its read had.
fn cleared_span(content: &str) -> Option<(usize, usize)> {
    let said = content.strip_prefix(CLEARED)?.strip_prefix(CLEARED_READ)?.split_once(CLEARED_READ_ON)?.0;
    let (first, last) = said.rsplit_once(", lines ")?.1.split_once('-')?;
    Some((number(first)?, number(last)?))
}

/// The first and last of the file's lines a result of `read_file` shows (or its condensed form), by their numbers.
pub(crate) fn read_span(content: &str) -> Option<(usize, usize)> {
    // A notebook's cells: no lines of the file.
    if content.starts_with(ca_tools::notebook::VIEW) {
        return None;
    }
    let mut numbers = content.lines().filter_map(line_number);
    let first = numbers.next()?;
    Some((first, numbers.next_back().unwrap_or(first)))
}

/// What the model reads of a read cleared from the window: how to read those lines of the file as it is now.
pub(crate) fn cleared_read(path: &str, (first, last): (usize, usize)) -> String {
    format!(
        "{CLEARED}{CLEARED_READ}{path}, lines {first}-{last}{CLEARED_READ_ON}\"path\":{},\"offset\":{first},\"limit\":{}}} gives them as the file is now.)",
        serde_json::Value::from(path),
        last - first + 1
    )
}

/// A handle as Code Arena names one: `r` and a number, up to `end`.
fn handle_at(s: &str, end: char) -> Option<&str> {
    let (h, _) = s.split_once(end)?;
    (h.len() > 1 && h.starts_with('r') && h[1..].bytes().all(|b| b.is_ascii_digit())).then_some(h)
}

fn number(s: &str) -> Option<usize> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A view's gap line, as [`aside_view`] writes it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gap<'a> {
    /// Its place among the view's lines: the head's lines before it.
    at: usize,
    /// The lines it leaves out, and the whole result's lines.
    left_out: usize,
    total: usize,
    /// The whole result's size in bytes, and its handle.
    bytes: usize,
    handle: &'a str,
}

impl Gap<'_> {
    /// Where the whole result's lines end among the view's: past them, only what came with the result (a note).
    fn whole_end(&self) -> usize {
        self.at + 1 + (self.total - self.at - self.left_out)
    }
    /// The number the whole result has the view's line `i` at.
    fn number(&self, i: usize) -> usize {
        if i > self.at { i + self.left_out } else { i + 1 }
    }
}

/// A view's gap line, only where [`aside_view`] puts it: after the head, which is the whole result's first lines (as
/// many as the line says, or else all of them up to [`VIEW_HEAD`]), with the end's lines after it.
fn view_gap<'a>(lines: &[&'a str]) -> Option<Gap<'a>> {
    lines.iter().take(VIEW_HEAD + 1).enumerate().find_map(|(at, l)| {
        let (left_out, rest) = l.strip_prefix(VIEW_GAP)?.split_once(VIEW_OF)?;
        let (total, rest) = rest.split_once(VIEW_NOT_SHOWN)?;
        let (bytes, rest) = rest.split_once(VIEW_ALL)?;
        let (counts, rest) = rest.split_once(VIEW_KEPT)?;
        let (left_out, total, bytes) = (number(left_out)?, number(total)?, number(bytes)?);
        // Numbers from a result's text: any size, so none of them may overflow what follows from them.
        let tail = total.checked_sub(at.checked_add(left_out)?)?;
        let fits = if counts.is_empty() {
            at == total.min(VIEW_HEAD) && tail <= VIEW_TAIL && (left_out == 0 || tail == VIEW_TAIL)
        } else {
            let (head, said) = counts.strip_prefix(VIEW_FIRST)?.split_once(VIEW_LAST)?;
            at == number(head)? && tail == number(said)? && tail <= VIEW_TAIL
        };
        fits.then_some(Gap { at, left_out, total, bytes, handle: handle_at(rest, ':')? })
    })
}

/// The handle a result the model reads names already, where Code Arena wrote it (a big result's view, a condensed
/// result), and the size in bytes of what it keeps when the text says. Condensing or clearing it again reuses that
/// handle, which holds the whole result, once the session's store says it keeps it (a new one would hold only what
/// the model read of it). A cleared result is short and never condensed or cleared again.
pub fn kept_handle(content: &str) -> Option<(&str, Option<usize>)> {
    if content.starts_with(SUMMARISED) {
        return Some((handle_at(content.lines().last()?.strip_prefix(CONDENSED_KEPT)?, ':')?, None));
    }
    view_gap(&content.lines().collect::<Vec<_>>()).map(|g| (g.handle, Some(g.bytes)))
}

/// A line's number as `read_file` and `read_result` give one: `{n:>6}\t` exactly.
fn line_number(line: &str) -> Option<usize> {
    let (n, _) = line.split_once('\t')?;
    let n = number(n.trim_start()).filter(|v| format!("{v:>6}") == n)?;
    Some(n)
}

/// Whether the result's own lines (`kept`, before `end`) are numbered already, as `read_file` and `read_result` number
/// them: those that carry a number in that form come first, by numbers that grow, and none after them does (a read's
/// line on where to read on, or a note, follows them). A table by ids (`1\t…`), or counts before a tab (`du`), are
/// not in that form.
fn numbered(lines: &[&str], kept: &[usize], end: usize) -> bool {
    let own: Vec<Option<usize>> = kept.iter().filter(|&&i| i < end).map(|&i| line_number(lines[i])).collect();
    let run = own.iter().take_while(|n| n.is_some()).count();
    run > 0 && own[run..].iter().all(Option::is_none) && own[..run].windows(2).all(|w| w[0] < w[1])
}

/// A used result as the model reads it from now on: its first lines, the lines that look like errors, its last
/// lines, and the handle that reads it whole again. The lines go by the numbers the whole result has them at (past
/// a view's gap too); lines numbered already keep their own, and what came after the result's own lines (a view's
/// list of the error lines it left out, a note) has none. `of_view`: `handle` holds the whole result `text` is a
/// view of, so it is read as one; else it is taken as the text it is.
pub fn condensed(text: &str, handle: Option<&str>, of_view: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let gap = if of_view { view_gap(&lines) } else { None };
    let end = gap.map_or(lines.len(), |g| g.whole_end());
    let mut keep: Vec<usize> = (0..lines.len().min(12)).collect();
    for (i, l) in lines.iter().enumerate() {
        let lower = l.to_ascii_lowercase();
        if KEY_WORDS.iter().any(|w| lower.contains(w)) && keep.len() < 60 {
            keep.push(i);
        }
    }
    keep.extend(lines.len().saturating_sub(8)..lines.len());
    keep.sort_unstable();
    keep.dedup();
    keep.retain(|i| gap.is_none_or(|g| *i != g.at));
    let own_numbers = numbered(&lines, &keep, end);
    let mut out =
        String::from("(Summarised: the model used this result already. Its key lines, with their numbers:)\n");
    let mut last = None;
    for i in keep {
        if let Some(l) = last
            && i > l + 1
        {
            out.push_str("   …\n");
        }
        let line: String = lines[i].chars().take(240).collect();
        if own_numbers || i >= end {
            out.push_str(&format!("{line}\n"));
        } else {
            let n = gap.map_or(i + 1, |g| g.number(i));
            out.push_str(&format!("{n:>5}: {line}\n"));
        }
        last = Some(i);
    }
    match (handle, gap) {
        (Some(h), Some(g)) if g.left_out > 0 => out.push_str(&format!(
            "{CONDENSED_KEPT}{h}: read_result {{\"id\":\"{h}\"}} reads it again; its lines {}-{} were never shown: {{\"id\":\"{h}\",\"from\":{}}} reads from there, and {{\"id\":\"{h}\",\"find\":\"text\"}} gives the lines that hold some text.)",
            g.at + 1,
            g.at + g.left_out,
            g.at + 1
        )),
        (Some(h), _) => out.push_str(&format!("{CONDENSED_KEPT}{h}: read_result {{\"id\":\"{h}\"}} reads it again.)")),
        (None, _) => out.push_str("(The rest is not kept: run the call again to see it whole.)"),
    }
    out
}

/// The most paths a summary lists as read, and as modified.
pub const MOST_PATHS: usize = 30;
const READ_OPEN: &str = "<read-files>";
const READ_CLOSE: &str = "</read-files>";
const MODIFIED_OPEN: &str = "<modified-files>";
const MODIFIED_CLOSE: &str = "</modified-files>";

/// The words a summary of `tokens` tokens may hold, said to the model: a third of the tokens, so that dense bullets
/// end before the cap cuts them (which would take the last sections, the next steps, first).
fn words_in(tokens: u64) -> u64 {
    (tokens * 35 / 100 / 10 * 10).max(100)
}

/// The sections a summary has, as the model that carries on from it reads them: what it needs first comes first, so
/// that a summary cut at its limit loses what matters least.
const SECTIONS: &str = "Write exactly these sections, in this order, as terse bullets, and leave out a section that has nothing in it:
## Next steps (in order)
## Critical context (what you would need again: exact names, values, errors)
## Goal
## Constraints and preferences
## Decisions (what was decided, and why)
## Progress
### Done
### In progress
### Blocked
Keep exact paths, commands and error messages. Each section is at most eight bullets. Write names and values in prose (the skill called gate-fix-X), not as `name: value` lines, and copy nothing that looks like a key, a token or a password.";

/// The request that asks for a summary of the older part of the conversation, in about `tokens` tokens.
pub fn summary_ask(tokens: u64) -> String {
    format!(
        "Summarize the conversation so far for yourself, to carry on the work from your summary alone. {SECTIONS} In all, within about {} words. Do not call any tool.",
        words_in(tokens)
    )
}

/// The same where the conversation begins with an earlier summary: the new one updates it.
pub fn merge_ask(tokens: u64) -> String {
    format!(
        "Summarize the conversation so far again, as an update of the earlier summary at its start: keep what it says that still holds, add what happened since, move what was In progress to Done when it was finished, and drop what no longer matters. {SECTIONS} In all, within about {} words. Do not call any tool.",
        words_in(tokens)
    )
}

/// The request that asks for a summary of a turn's earlier steps, in about `tokens` tokens; `merge`: the steps
/// begin with an earlier summary of steps, which the new one updates.
pub fn steps_ask(tokens: u64, merge: bool) -> String {
    let (again, update) = if merge {
        (
            " again",
            ", as an update of the summary of earlier steps at their start (what still holds, kept; what was in progress and is done, moved to done)",
        )
    } else {
        ("", "")
    };
    format!(
        "(Code Arena: summarize the steps above{again}, of the task this message gave you{update}, for yourself to go on from, in this order: what is left to do, next first; what you would need again (exact names, values, errors); what was changed (files, and how); what was found; what was tried and failed. Facts, not a story; keep paths, names, commands and numbers. Write names and values in prose (the skill called gate-fix-X), not as `name: value` lines, and copy nothing that looks like a key, a token or a password. Within about {} words.)",
        words_in(tokens)
    )
}

/// The most characters of the person's wish a summary is asked with: a small window's request has to hold it too.
const WISH_CHARS: usize = 1_000;

/// The ask with what the person wants the summary to keep in mind (`/compact WORDS`), after what every summary holds.
pub fn with_wish(ask: String, wish: Option<&str>) -> String {
    let Some(wish) = wish else { return ask };
    let wish: String = wish.chars().take(WISH_CHARS).collect();
    format!("{ask}\n\nThe person asks you to keep this in mind above all, beside every part asked for before: {wish}")
}

/// What the ask for a summary of `tokens` tokens gets after it, when the first try was cut at its limit.
pub fn shorter_ask(tokens: u64) -> String {
    format!(
        " (A first try was cut off at its limit. Be much shorter: at most {} words, what is left to do first.)",
        (words_in(tokens) / 2).max(50)
    )
}

/// The paths a call's arguments name, as the tools take them (`path`, or `file_path`).
fn path_of(arguments: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(arguments).ok()?;
    ["path", "file_path"].iter().find_map(|k| v.get(k).and_then(|p| p.as_str())).map(str::to_string)
}

/// What the calls did with one file: the line ranges read (none: all of it, or not known), or the times changed.
#[derive(Debug, Clone, PartialEq)]
struct Worked {
    path: String,
    spans: Option<Vec<(usize, usize)>>,
    changes: usize,
}

/// The most line ranges a file read lists: past them the first ones go.
const MOST_SPANS: usize = 4;

impl Worked {
    /// One line of a list: the path, then the lines read of it or how often it was changed.
    fn line(&self) -> String {
        match &self.spans {
            Some(s) if !s.is_empty() => {
                let spans: Vec<String> = s.iter().map(|(a, b)| format!("{a}-{b}")).collect();
                format!("{} (lines {})", self.path, spans.join(", "))
            }
            _ if self.changes > 1 => format!("{} ({} changes)", self.path, self.changes),
            _ => self.path.clone(),
        }
    }

    /// A list's line read back; a path alone is all of a file, or one change of it.
    fn of_line(line: &str) -> Worked {
        let plain = Worked { path: line.to_string(), spans: None, changes: 1 };
        let Some((path, said)) = line.strip_suffix(')').and_then(|l| l.rsplit_once(" (")) else { return plain };
        if let Some(n) = said.strip_suffix(" changes").and_then(number) {
            return Worked { path: path.to_string(), spans: None, changes: n };
        }
        let spans: Option<Vec<(usize, usize)>> = said.strip_prefix("lines ").and_then(|l| {
            l.split(", ").map(|r| r.split_once('-').and_then(|(a, b)| Some((number(a)?, number(b)?)))).collect()
        });
        match spans {
            Some(spans) => Worked { path: path.to_string(), spans: Some(spans), changes: 1 },
            None => plain,
        }
    }

    /// Another account of the same file, an earlier one: the ranges joined (all of it stays all), the changes added.
    fn and(&mut self, earlier: Worked) {
        self.changes = self.changes.saturating_add(earlier.changes);
        self.spans = match (self.spans.take(), earlier.spans) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                a.sort_unstable();
                let mut joined: Vec<(usize, usize)> = Vec::new();
                for (from, to) in a {
                    match joined.last_mut() {
                        Some(m) if from <= m.1.saturating_add(1) => m.1 = m.1.max(to),
                        _ => joined.push((from, to)),
                    }
                }
                joined.drain(..joined.len().saturating_sub(MOST_SPANS));
                Some(joined)
            }
            _ => None,
        };
    }
}

/// Adds one account of a file to a list, most recent first, a file once.
fn add_worked(list: &mut Vec<Worked>, earlier: Worked) {
    match list.iter_mut().find(|w| w.path == earlier.path) {
        Some(w) => w.and(earlier),
        None => list.push(earlier),
    }
}

/// The lines a `read_file` call read: none when it read the whole file. By the numbers its result shows where it
/// is there still, else by what the call asked.
fn spans_read(arguments: &str, result: Option<&str>) -> Option<Vec<(usize, usize)>> {
    let v: serde_json::Value = serde_json::from_str(arguments).ok()?;
    let (offset, limit) = (v["offset"].as_u64(), v["limit"].as_u64());
    // A notebook read in part: cells, whose lines are not known.
    if result.is_some_and(|r| r.starts_with(ca_tools::notebook::VIEW)) {
        let part = ["offset", "limit", "tail", "around"].iter().any(|k| !v[*k].is_null());
        return (part || result.is_some_and(|r| r.contains("read on with offset "))).then(Vec::new);
    }
    // Cleared from the window: its line says which lines it had, whether or not that was all of the file.
    if let Some(span) = result.and_then(cleared_span) {
        return Some(vec![span]);
    }
    // Cut by the result budget, or by the page: the line after says where to read on.
    let cut = result.is_some_and(|r| r.lines().any(|l| l.starts_with("… ") && l.contains("read on with offset ")));
    // The end of a file, or the lines about one: a part of it, whether or not a line says where to read on.
    let (tail, around) = (v["tail"].as_u64(), v["around"].as_u64());
    if offset.is_none() && limit.is_none() && tail.is_none() && around.is_none() && !cut {
        return None;
    }
    if let Some(span) = result.filter(|r| !r.starts_with(CLEARED)).and_then(read_span) {
        return Some(vec![span]);
    }
    // The end of a file, or the lines about one, with a result that shows none of its lines (the read failed), or
    // the end with none known: no lines to list (the call is left out).
    if tail.is_some() || (around.is_some() && result.is_some_and(|r| !r.starts_with(CLEARED))) {
        return Some(vec![]);
    }
    if let Some(at) = around {
        let n = limit.unwrap_or(40).clamp(1, 2000) as usize;
        let first = (at as usize).saturating_sub(n / 2).max(1);
        return Some(vec![(first, first + n - 1)]);
    }
    let first = offset.unwrap_or(1).max(1) as usize;
    Some(vec![(first, first.saturating_add((limit? as usize).saturating_sub(1)))])
}

/// The files read and the files changed by the calls in `messages`, each most recent first, a file once.
fn files_of(messages: &[Message]) -> (Vec<Worked>, Vec<Worked>) {
    let (mut read, mut modified) = (Vec::new(), Vec::new());
    let results: std::collections::HashMap<&str, &str> =
        messages.iter().filter_map(|m| Some((m.tool_call_id.as_deref()?, m.content.as_str()))).collect();
    for c in messages.iter().rev().flat_map(|m| m.tool_calls.iter().rev()) {
        let (list, spans) = match c.name.as_str() {
            // An outline reads none of the file's lines.
            "read_file"
                if serde_json::from_str::<serde_json::Value>(&c.arguments).is_ok_and(|v| v["outline"] == true) =>
            {
                continue;
            }
            "read_file" => match spans_read(&c.arguments, results.get(c.id.as_str()).copied()) {
                // A part of the file whose lines are not known: nothing to say of it.
                Some(s) if s.is_empty() => continue,
                spans => (&mut read, spans),
            },
            "edit_file" | "write_file" | ca_tools::notebook::NAME => (&mut modified, None),
            // Its arguments do not name the files: its result does.
            ca_tools::code_change::NAME => {
                let args = serde_json::from_str(&c.arguments).unwrap_or_default();
                let result = results.get(c.id.as_str()).copied().unwrap_or_default();
                for path in ca_tools::code_change::files_in(&args, result) {
                    add_worked(&mut modified, Worked { path, spans: None, changes: 1 });
                }
                continue;
            }
            _ => continue,
        };
        if let Some(path) = path_of(&c.arguments) {
            // A read changes nothing.
            let changes = usize::from(c.name != "read_file");
            add_worked(list, Worked { path, spans, changes });
        }
    }
    (read, modified)
}

/// The lines the blocks of a text of summaries hold between their tags, the last block's first (the newest).
fn block<'a>(text: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let (open, close) = (format!("{open}\n"), format!("\n{close}"));
    let blocks: Vec<&str> =
        text.split(open.as_str()).skip(1).filter_map(|rest| Some(rest.split_once(close.as_str())?.0)).collect();
    blocks.into_iter().rev().flat_map(str::lines).filter(|l| !l.trim().is_empty()).collect()
}

/// `text` without its lists of files (a model that updates a summary may copy them).
pub fn without_file_lists(text: &str) -> String {
    let mut out = text.to_string();
    for (open, close) in [(READ_OPEN, READ_CLOSE), (MODIFIED_OPEN, MODIFIED_CLOSE)] {
        while let Some((before, rest)) = out.split_once(open) {
            let Some((_, after)) = rest.split_once(close) else { break };
            out = format!("{}{}", before.trim_end(), after);
        }
    }
    out.trim_end().to_string()
}

/// The lists of files a summary ends with, made from the calls and not by the model: the files the calls in
/// `messages` read (with the lines of those read in part) and changed (with how often), then those the
/// `earlier` summaries list (cumulative across compactions), each at most [`MOST_PATHS`], most recent first.
/// Empty when there are none.
pub fn file_lists(messages: &[Message], earlier: Option<&str>) -> String {
    let (read, modified) = files_of(messages);
    let merged = |mut all: Vec<Worked>, open: &str, close: &str| -> Vec<String> {
        for line in earlier.map(|t| block(t, open, close)).unwrap_or_default() {
            add_worked(&mut all, Worked::of_line(line));
        }
        all.truncate(MOST_PATHS);
        all.iter().map(Worked::line).collect()
    };
    let read = merged(read, READ_OPEN, READ_CLOSE);
    let modified = merged(modified, MODIFIED_OPEN, MODIFIED_CLOSE);
    let mut out = String::new();
    if !read.is_empty() {
        out.push_str(&format!("\n\n{READ_OPEN}\n{}\n{READ_CLOSE}", read.join("\n")));
    }
    if !modified.is_empty() {
        out.push_str(&format!("\n{MODIFIED_OPEN}\n{}\n{MODIFIED_CLOSE}", modified.join("\n")));
        if read.is_empty() {
            out.insert(0, '\n');
        }
    }
    out
}

/// Whether a summary went round in a loop (the same few words again and again).
pub fn looped(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < 200 {
        return false;
    }
    let tail: std::collections::HashSet<&str> = words[words.len() - 200..].iter().copied().collect();
    tail.len() < 20
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_keeps_room_for_the_answer() {
        let w = Window::new(Some(131_072), Some(32_768), Some(80), 25);
        assert_eq!(w.reserve, 16_384, "at most an eighth of the window");
        assert_eq!(w.limit(), 114_688);
        assert_eq!(w.threshold(), 104_857);
        let off = Window::new(Some(32_768), None, None, 25);
        assert_eq!(off.threshold(), off.limit());
    }

    #[test]
    fn it_learns_the_characters_a_token_holds() {
        let mut w = Window::default();
        w.learn(40_000, 10_000);
        assert!((w.chars_per_token - 4.0).abs() < 1e-9);
        assert_eq!(w.tokens(4_000), 1_000);
        w.learn(10, 0);
        assert!((w.chars_per_token - 4.0).abs() < 1e-9, "no count, nothing learned");
        w.engine_holds(20_000);
        assert_eq!(
            (short_tokens(20_480), short_tokens(32_768), short_tokens(20_000), short_tokens(900)),
            ("20.5k".into(), "32.8k".into(), "20k".into(), "900".into())
        );
        assert_eq!(w.size, 20_000);
    }

    #[test]
    fn a_condensed_result_keeps_its_key_lines() {
        let mut text = String::new();
        for i in 1..=300 {
            text.push_str(&format!("line {i}\n"));
            if i == 150 {
                text.push_str("error[E0425]: cannot find value `totl`\n");
            }
        }
        let c = condensed(&text, Some("r4"), false);
        assert!(c.contains("    1: line 1"));
        assert!(c.contains("  151: error[E0425]: cannot find value `totl`"));
        assert!(c.contains("  301: line 300"));
        assert!(c.ends_with("read_result {\"id\":\"r4\"} reads it again.)"));
        assert!(c.len() < text.len() / 3);
    }

    /// The handle a result names, as [`kept_handle`] reads it.
    fn named(content: &str) -> Option<&str> {
        kept_handle(content).map(|(h, _)| h)
    }

    #[test]
    fn a_view_condensed_keeps_the_handle_of_the_whole_result_its_line_numbers_and_where_to_read() {
        let whole: String =
            (1..=300).map(|i| format!("out {i}{}\n", if i == 150 { " error: bad" } else { "" })).collect();
        let view = aside_view(&whole, "r1", 48_000, false);
        assert!(view.contains("\n… 180 of 300 lines not shown ("), "{view}");
        assert_eq!(kept_handle(&view), Some(("r1", Some(whole.len()))));
        // A note after the view (a mended call's) is no line of the result.
        let noted = format!("{view}\n\nThis call was mended before it ran: x. Call read_file so next time.");
        let c = condensed(&noted, named(&noted), true);
        assert_eq!(kept_handle(&c), Some(("r1", None)));
        assert!(
            c.ends_with(
                "(It is kept whole as r1: read_result {\"id\":\"r1\"} reads it again; its lines 81-260 were never shown: {\"id\":\"r1\",\"from\":81} reads from there, and {\"id\":\"r1\",\"find\":\"text\"} gives the lines that hold some text.)"
            ),
            "{c}"
        );
        // The view's end goes by the numbers the whole result has (read_result from N gives that line).
        let lines: Vec<&str> = whole.lines().collect();
        assert!(c.contains("    1: out 1\n") && c.contains("  300: out 300\n"), "{c}");
        assert!(c.contains(&format!("  295: {}\n", lines[294])), "{c}");
        assert!(c.contains("\nThis call was mended") && !c.contains("  301:") && !c.contains("  302:"), "{c}");
        assert!(!c.contains("lines not shown"), "{c}");
        // Cleared later, the line names the same handle.
        assert_eq!(
            cleared(c.len(), named(&c)),
            format!(
                "(Cleared to make room in the window: this result ({} characters) is kept as r1. read_result {{\"id\":\"r1\"}} reads it again.)",
                c.len()
            )
        );
        assert_eq!(cleared(5, None), "(Cleared to make room in the window: this result had 5 characters.)");
        // A view that leaves nothing out (its lines only cut) reads on from its first line, and has no more hints.
        let long: String = (1..=100).map(|i| format!("{i} {}\n", "y".repeat(400))).collect();
        let view = aside_view(&long, "r2", 48_000, false);
        assert!(view.contains("\n… 0 of 100 lines not shown (") && view.contains("\"from\":1,"), "{view}");
        let c = condensed(&view, named(&view), true);
        assert!(c.contains("  100: 100 y") && c.ends_with("reads it again.)"), "{c}");
        let short: String = (1..=20).map(|i| format!("{i} {}\n", "y".repeat(1000))).collect();
        assert_eq!(kept_handle(&aside_view(&short, "r3", 48_000, false)), Some(("r3", Some(short.len()))));
    }

    #[test]
    fn a_commands_view_lists_the_error_lines_it_leaves_out_by_their_numbers() {
        let whole: String =
            (1..=500).map(|i| format!("{}\n", if i == 250 { "error: it broke" } else { "ok" })).collect();
        let view = aside_view(&whole, "r3", 16_000, true);
        assert!(
            view.ends_with("\nLines not shown that look like errors, by their numbers:\n   250: error: it broke"),
            "{view}"
        );
        assert!(!aside_view(&whole, "r3", 16_000, false).contains("error"), "only a command's view lists them");
        // Condensed, the listed lines keep their own numbers, and the handle stays.
        let c = condensed(&view, named(&view), true);
        assert!(c.contains("\n   250: error: it broke\n") && c.contains("\nLines not shown that look"), "{c}");
        assert!(c.contains("(It is kept whole as r3: read_result {\"id\":\"r3\"} reads it again; its lines 81-460"));
    }

    #[test]
    fn a_commands_view_lists_a_failed_tests_lines_and_keeps_its_handle() {
        let failure = "=== RUN   TestX\n    x_test.go:12: got 1 want 2\n--- FAIL: TestX (0.00s)\n";
        // Short lines: the view shows its usual start and end. Long ones: as many as fit, which its line counts.
        for (pad, counted) in [(0, false), (150, true)] {
            let noise: String = (1..=200).map(|i| format!("ok {i} {}\n", "w".repeat(pad))).collect();
            let whole = format!("{noise}{failure}{noise}");
            let view = aside_view(&whole, "r5", 4_000, true);
            assert!(view.chars().count() <= 4_000, "{}", view.len());
            assert_eq!(view.contains(VIEW_FIRST), counted, "{view}");
            assert!(
                view.ends_with(&format!(
                    "\n{VIEW_ERRORS}\n   202:     x_test.go:12: got 1 want 2\n   203: --- FAIL: TestX (0.00s)"
                )),
                "{view}"
            );
            assert_eq!(kept_handle(&view), Some(("r5", Some(whole.len()))));
            let c = condensed(&view, named(&view), true);
            assert!(c.contains("\n   203: --- FAIL: TestX (0.00s)\n"), "{c}");
            assert_eq!(kept_handle(&c), Some(("r5", None)));
        }
    }

    #[test]
    fn a_view_too_long_for_its_budget_shows_fewer_lines_and_says_how_many_where_its_handle_is_read() {
        let whole: String = (1..=300).map(|i| format!("{i} {}\n", "w".repeat(200))).collect();
        let view = aside_view(&whole, "r9", 5_733, false);
        assert!(view.chars().count() <= 5_733, "{}", view.len());
        let gap = view.lines().find(|l| l.starts_with(VIEW_GAP)).expect("gap");
        assert_eq!(
            gap,
            format!(
                "… 274 of 300 lines not shown ({} characters in all, of which the first 17 lines and the last 9). It is kept as r9: read_result {{\"id\":\"r9\",\"from\":18,\"lines\":200}} reads on, and {{\"id\":\"r9\",\"find\":\"text\"}} gives the lines that hold some text.",
                whole.len()
            )
        );
        assert_eq!(kept_handle(&view), Some(("r9", Some(whole.len()))));
        let c = condensed(&view, Some("r9"), true);
        assert!(c.contains("its lines 18-291 were never shown") && c.contains("  300: 300 w"), "{c}");
        // Read back with a line before it, its start is not as long as it says: not its own handle.
        assert_eq!(kept_handle(&format!("#7 (tool):\n{view}")), None);
        // The least budget a batch of reads leaves still names the handle, with a line of each end.
        let view = aside_view(&whole, "r9", 500, false);
        assert!(view.chars().count() <= 600 && kept_handle(&view).is_some(), "{view}");
    }

    #[test]
    fn a_handle_quoted_in_a_result_is_not_taken_for_its_own() {
        // A file or an output that quotes Code Arena's own words: not where Code Arena writes them.
        let quoted = format!(
            "{}… 5 of 900 lines not shown (900 characters in all). It is kept as r9: read_result\n(It is kept whole as r8: read_result)\n",
            "x\n".repeat(10)
        );
        assert_eq!(kept_handle(&quoted), None);
        // A view read back with a line before it (session_read's "#N (tool):"): its gap is not where a view has it.
        let whole: String = (1..=50).map(|i| format!("{i} {}\n", "z".repeat(400))).collect();
        let view = aside_view(&whole, "r4", 48_000, false);
        assert!(kept_handle(&view).is_some());
        assert_eq!(kept_handle(&format!("#7 (tool):\n{view}")), None);
        let whole: String = (1..=300).map(|i| format!("{i}\n")).collect();
        assert_eq!(kept_handle(&format!("#7 (tool):\n{}", aside_view(&whole, "r4", 48_000, false))), None);
        // A cleared result is never condensed or cleared again: its line names no handle to reuse.
        assert_eq!(named(&cleared(12_000, Some("r5"))), None);
        assert_eq!(
            named("(Summarised: …)\n(It is kept whole as r2: read_result {\"id\":\"r2\"} reads it again.)"),
            Some("r2")
        );
    }

    #[test]
    fn a_gap_line_with_numbers_past_what_a_count_holds_is_no_view() {
        let gap = |left_out: &str, total: &str| {
            format!("{VIEW_GAP}{left_out}{VIEW_OF}{total}{VIEW_NOT_SHOWN}1{VIEW_ALL}{VIEW_KEPT}r1: read_result")
        };
        let most = usize::MAX.to_string();
        // At any of a command's first lines, past its exit code: no handle, and nothing overflows.
        for at in 1..=VIEW_HEAD {
            let head: String = std::iter::once("Exit code 0".to_string())
                .chain((1..at).map(|i| format!("{i}")))
                .collect::<Vec<_>>()
                .join("\n");
            let text = format!("{head}\n{}\n{}", gap(&most, "2"), "x\n".repeat(50));
            assert_eq!(kept_handle(&text), None, "at {at}");
            let _ = condensed(&format!("{text}{}", "y".repeat(3_000)), Some("r2"), true);
        }
        // Numbers that fit together at their largest: read as a view, and condensed without overflowing.
        let head: String = (1..=VIEW_HEAD).map(|i| format!("{i}\n")).collect();
        let tail: String = (1..=VIEW_TAIL).map(|i| format!("end {i}\n")).collect();
        let left_out = (usize::MAX - VIEW_HEAD - VIEW_TAIL).to_string();
        let text = format!("{head}{}\n{tail}", gap(&left_out, &most));
        assert_eq!(kept_handle(&text), Some(("r1", Some(1))));
        let c = condensed(&text, Some("r1"), true);
        assert!(c.contains(&format!("{:>5}: end {VIEW_TAIL}\n", usize::MAX)), "{c}");
    }

    #[test]
    fn lines_numbered_already_keep_their_numbers_when_condensed() {
        let read: String = (1..=300).map(|i| format!("{i:>6}\tline {i}\n")).collect();
        let c = condensed(&read, Some("r2"), false);
        assert!(c.contains("\n     1\tline 1\n") && c.contains("\n   300\tline 300\n"), "{c}");
        assert!(!c.contains(":      1\t"), "numbered once: {c}");
        // A read's page with the line on where to read on, and a note after it.
        let page = format!(
            "{read}… lines 1-300 of 900 shown; read on with offset 301.\n\nThis call was mended before it ran: x."
        );
        let c = condensed(&page, Some("r2"), false);
        assert!(c.contains("\n   300\tline 300\n… lines 1-300 of 900 shown;") && !c.contains(":      1\t"), "{c}");
        assert!(c.contains("\nThis call was mended") && !c.contains(": This call"), "{c}");
        // A view of a read: its head and its end keep their numbers.
        let big: String = (1..=2000).map(|i| format!("{i:>6}\tline {i}\n")).collect();
        let c = condensed(&aside_view(&big, "r6", 48_000, false), Some("r6"), true);
        assert!(c.contains("\n     1\tline 1\n") && c.contains("\n  2000\tline 2000\n") && !c.contains(":   "), "{c}");
        // Counts before a tab (du, git's numstat) are not line numbers: the lines get theirs.
        let sizes: String = (1..=300).map(|i| format!("{}\tdir{i}\n", i * 40)).collect();
        assert!(condensed(&sizes, None, false).contains("\n    1: 40\tdir1\n"));
        // Nor is a table by ids, though its first rows go 1, 2, 3.
        let table: String = (1..=300).map(|i| format!("{}\tname {i}\n", i + if i > 3 { 1000 } else { 0 })).collect();
        assert!(condensed(&table, None, false).contains("\n    1: 1\tname 1\n"), "{}", condensed(&table, None, false));
    }

    #[test]
    fn a_compaction_is_sized_from_the_room_above_the_prefix() {
        for (size, prefix) in
            [(16_384u64, 9_300u64), (32_768, 9_300), (32_768, 17_600), (131_000, 9_300), (131_000, 17_600)]
        {
            let w = Window::new(Some(size), Some(4_096), Some(80), 25);
            let b = w.budgets(prefix).expect("the prefix leaves room");
            assert!(w.threshold() > prefix, "{size}/{prefix}");
            assert!(
                prefix + b.kept + b.summary <= w.threshold(),
                "{size}/{prefix}: {prefix} + {} + {} past {}",
                b.kept,
                b.summary,
                w.threshold()
            );
            assert!(b.kept <= size * 25 / 100 && b.kept <= w.room(prefix) * 45 / 100, "{size}/{prefix}");
            assert!((512..=8192).contains(&b.summary) && b.summary <= (w.room(prefix) * 20 / 100).max(512));
        }
        // 16K with a 9.3K prefix, in numbers.
        let w = Window::new(Some(16_384), Some(4_096), Some(80), 25);
        assert_eq!((w.reserve, w.limit(), w.threshold(), w.room(9_300)), (2_048, 14_336, 13_107, 5_036));
        assert_eq!(w.budgets(9_300), Some(Budgets { kept: 2_266, summary: 1_007 }));
        // The same window with the person's real prefix of 17.6K: it does not fit, and says so.
        assert!(w.prefix_over(17_600) && w.budgets(17_600).is_none() && w.prefix_heavy(17_600));
        assert!(!w.prefix_heavy(9_300) && w.prefix_heavy(9_900));
        // Whatever the prefix, kept and summary never take what the threshold leaves out.
        for prefix in (0..w.limit()).step_by(250) {
            let b = w.budgets(prefix).expect("room");
            assert!(
                b.summary >= 512 && (b.kept == KEPT_FLOOR || prefix + b.kept + b.summary <= w.threshold()),
                "{prefix}"
            );
        }
    }

    #[test]
    fn the_threshold_follows_the_window_and_the_engines_window_still_wins() {
        // 80% of the model's own window: no fixed ceiling, whatever the size.
        assert_eq!(Window::new(Some(200_000), Some(32_768), Some(80), 25).threshold(), 160_000);
        assert_eq!(Window::new(Some(1_000_000), Some(32_768), Some(80), 25).threshold(), 800_000);
        assert_eq!(Window::new(Some(1_000_000), Some(32_768), Some(95), 25).threshold(), 950_000);
        // Off: as far as a request may go.
        let off = Window::new(Some(1_000_000), Some(32_768), None, 25);
        assert_eq!(off.threshold(), off.limit());
        // Nothing said: the 32,768 fallback, said so by `window_from`.
        assert_eq!(Window::new(None, None, Some(80), 25).threshold(), 26_214);
        // The window an engine said it holds (engine-windows.json, or its refusal) is the size from then on, and
        // every size follows from it.
        let mut w = Window::new(Some(131_072), Some(32_768), Some(80), 25);
        w.engine_holds(32_768);
        assert_eq!((w.size, w.reserve, w.limit(), w.threshold()), (32_768, 4_096, 28_672, 26_214));
        assert_eq!(w.room(17_600), 11_072);
        let b = w.budgets(17_600).expect("room at 32K");
        assert_eq!((b.kept, b.summary), (4_982, 2_214));
        assert_eq!(w.result_chars(), 11_466);
    }

    #[test]
    fn a_result_and_a_message_take_a_share_of_the_window() {
        let at = |size: u64| Window::new(Some(size), Some(4_096), Some(80), 25);
        assert_eq!(at(16_384).result_chars(), 5_733);
        assert_eq!(at(32_768).result_chars(), 11_466);
        assert_eq!(at(131_000).result_chars(), 45_850);
        assert_eq!(at(4_096).result_chars(), 4_000, "never under 4,000");
        assert_eq!(at(1_000_000).result_chars(), 48_000, "never over 48,000");
        let (file, message) = at(16_384).mention_chars();
        assert!(file < message && message < 7_000, "{file} {message}");
        let (file, message) = at(131_000).mention_chars();
        assert!(file > 16_000 && file <= 2 * at(131_000).result_chars() && message > file, "{file} {message}");
    }

    #[test]
    fn a_compaction_that_left_the_request_over_waits_for_it_to_grow_by_a_tenth_of_the_window() {
        let w = Window::new(Some(16_384), Some(4_096), Some(80), 25);
        let mut p = Pressure::default();
        assert!(p.may_compact(&w, 14_000), "none before");
        p.compacted(&w, 12_000);
        assert!(p.still_over.is_none(), "under the threshold: nothing to wait for");
        p.compacted(&w, 13_500);
        assert!(!p.may_compact(&w, 13_600) && !p.may_compact(&w, 15_000));
        assert!(p.may_compact(&w, 13_500 + 1_638));
    }

    #[test]
    fn a_summary_over_its_allotment_is_cut_at_a_line() {
        let long: String = (1..=100).map(|i| format!("line {i}\n")).collect();
        assert_eq!(summary_within("short".into(), 100, 3.5), "short");
        let cut = summary_within(long, 50, 3.5);
        assert!(cut.len() < 250 && cut.starts_with("line 1\n") && cut.ends_with("cut to fit the window.)"), "{cut}");
        assert!(!cut.contains("line 3\nline 4\n(The"), "whole lines only: {cut}");
    }

    #[test]
    fn a_summary_in_a_loop_is_seen() {
        assert!(looped(&"and then ".repeat(150)));
        assert!(!looped(&(0..300).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ")));
    }

    #[test]
    fn what_a_summary_is_asked_for_is_pinned() {
        let ask = summary_ask(1_007);
        assert!(ask.starts_with("Summarize the conversation so far for yourself, to carry on the work from your summary alone. Write exactly these sections"));
        assert!(ask.contains(
            "Write exactly these sections, in this order, as terse bullets, and leave out a section that has nothing in it:\n## Next steps (in order)\n## Critical context (what you would need again: exact names, values, errors)\n## Goal\n## Constraints and preferences\n## Decisions (what was decided, and why)\n## Progress\n### Done\n### In progress\n### Blocked\nKeep exact paths"
        ));
        assert!(ask.ends_with("In all, within about 350 words. Do not call any tool."), "{ask}");
        assert!(ask.contains("Each section is at most eight bullets. Write names and values in prose (the skill called gate-fix-X), not as `name: value` lines, and copy nothing that looks like a key, a token or a password. In all"));
        let merge = merge_ask(1_007);
        assert!(merge.starts_with("Summarize the conversation so far again, as an update of the earlier summary at its start: keep what it says that still holds"));
        assert!(
            merge.contains("move what was In progress to Done")
                && merge.ends_with("within about 350 words. Do not call any tool.")
        );
        assert_eq!(
            steps_ask(512, false),
            "(Code Arena: summarize the steps above, of the task this message gave you, for yourself to go on from, in this order: what is left to do, next first; what you would need again (exact names, values, errors); what was changed (files, and how); what was found; what was tried and failed. Facts, not a story; keep paths, names, commands and numbers. Write names and values in prose (the skill called gate-fix-X), not as `name: value` lines, and copy nothing that looks like a key, a token or a password. Within about 170 words.)"
        );
        assert!(steps_ask(512, true).starts_with("(Code Arena: summarize the steps above again, of the task this message gave you, as an update of the summary of earlier steps"));
        assert_eq!(
            shorter_ask(1_007),
            " (A first try was cut off at its limit. Be much shorter: at most 175 words, what is left to do first.)"
        );
    }

    #[test]
    fn the_persons_wish_goes_after_what_every_summary_is_asked_for() {
        assert_eq!(with_wish("Ask.".into(), None), "Ask.");
        let asked = with_wish(summary_ask(1_007), Some("the port numbers"));
        assert!(asked.starts_with(&summary_ask(1_007)) && asked.ends_with(": the port numbers"), "{asked}");
        assert!(with_wish(String::new(), Some(&"é".repeat(5_000))).chars().count() < 1_200);
    }

    #[test]
    fn a_summary_is_asked_for_a_third_of_its_cap_in_words_so_that_it_ends_before_the_cap() {
        assert!(summary_ask(1_400).ends_with("In all, within about 490 words. Do not call any tool."));
        assert!(merge_ask(1_400).ends_with("within about 490 words. Do not call any tool."));
        assert!(steps_ask(1_400, false).ends_with("Within about 490 words.)"));
        assert_eq!(words_in(10), 100, "never under a hundred");
    }

    #[test]
    fn the_lists_say_which_lines_were_read_and_how_often_a_file_changed_and_go_on_in_the_next() {
        let call = |id: &str, name: &str, args: &str| {
            let mut m = Message::assistant("");
            m.tool_calls = vec![ca_llm::ToolCall { id: id.into(), name: name.into(), arguments: args.into() }];
            m
        };
        let older = vec![
            call("1", "read_file", r#"{"path":"a.rs","offset":1,"limit":40}"#),
            call("2", "read_file", r#"{"path":"a.rs","offset":200,"limit":2000}"#),
            Message::tool("2", "   200\tx\n   201\ty\n"),
            call("3", "read_file", r#"{"path":"b (old).rs"}"#),
            call("4", "edit_file", r#"{"path":"a.rs"}"#),
            call("5", "edit_file", r#"{"path":"a.rs"}"#),
        ];
        let first = file_lists(&older, None);
        assert_eq!(
            first,
            "\n\n<read-files>\nb (old).rs\na.rs (lines 1-40, 200-201)\n</read-files>\n<modified-files>\na.rs (2 changes)\n</modified-files>"
        );
        let next = vec![
            call("6", "read_file", r#"{"path":"a.rs","offset":41,"limit":10}"#),
            call("7", "write_file", r#"{"path":"a.rs"}"#),
        ];
        assert_eq!(
            file_lists(&next, Some(&first)),
            "\n\n<read-files>\na.rs (lines 1-50, 200-201)\nb (old).rs\n</read-files>\n<modified-files>\na.rs (3 changes)\n</modified-files>"
        );
    }

    #[test]
    fn the_end_of_a_file_or_lines_about_one_are_a_part_and_an_outline_reads_none() {
        let call = |id: &str, args: &str| {
            let mut m = Message::assistant("");
            m.tool_calls = vec![ca_llm::ToolCall { id: id.into(), name: "read_file".into(), arguments: args.into() }];
            m
        };
        let older = vec![
            call("1", r#"{"path":"end.log","tail":2}"#),
            Message::tool("1", "  2999\tx\n  3000\ty\n"),
            call("2", r#"{"path":"mid.log","around":100,"limit":10}"#),
            call("3", r#"{"path":"big.log","outline":true}"#),
            Message::tool("3", "big.log: 1.0 GB, 9 lines, UTF-8, a log.\nFirst lines:\n  1: a"),
        ];
        assert_eq!(
            file_lists(&older, None),
            "\n\n<read-files>\nmid.log (lines 95-104)\nend.log (lines 2999-3000)\n</read-files>"
        );
    }

    #[test]
    fn an_end_or_lines_about_one_that_read_nothing_or_are_not_known_are_not_listed() {
        let call = |id: &str, args: &str| {
            let mut m = Message::assistant("");
            m.tool_calls = vec![ca_llm::ToolCall { id: id.into(), name: "read_file".into(), arguments: args.into() }];
            m
        };
        let older = vec![
            call("1", r#"{"path":"short.log","around":900,"limit":10}"#),
            Message::tool("1", "short.log has 40 lines: line 900 is past its end"),
            call("2", r#"{"path":"end.log","tail":20}"#),
            call("3", r#"{"path":"mid.log","around":5000,"limit":9000}"#),
        ];
        assert_eq!(file_lists(&older, None), "\n\n<read-files>\nmid.log (lines 4000-5999)\n</read-files>");
    }

    #[test]
    fn a_read_in_part_is_listed_by_its_lines_cleared_or_cut_by_the_page() {
        let call = |id: &str, args: &str| {
            let mut m = Message::assistant("");
            m.tool_calls = vec![ca_llm::ToolCall { id: id.into(), name: "read_file".into(), arguments: args.into() }];
            m
        };
        let older = vec![
            // Cut by the result budget, then cleared from the window before the summary.
            call("1", r#"{"path":"cut.rs"}"#),
            Message::tool("1", cleared_read("cut.rs", (1, 300))),
            // The page's end: more lines follow.
            call("2", r#"{"path":"long.rs"}"#),
            Message::tool("2", "     1\ta\n  2000\tb\n… 40 more lines: read on with offset 2001."),
        ];
        assert_eq!(
            file_lists(&older, None),
            "\n\n<read-files>\nlong.rs (lines 1-2000)\ncut.rs (lines 1-300)\n</read-files>"
        );
    }

    #[test]
    fn a_reads_lines_are_known_whatever_is_said_after_them() {
        for after in ["", "tag k7fd", "… 40 more lines: read on with offset 3.\ntag k7fd"] {
            assert_eq!(read_span(&format!("     1\ta\n     2\tb\n{after}")), Some((1, 2)), "{after}");
        }
    }

    #[test]
    fn the_lists_of_every_summary_before_go_on() {
        // A session taken up again reads one note with the summary of earlier turns, then of a turn's steps.
        let earlier = "a\n\n<read-files>\nfirst.rs\n</read-files>\n\n## The steps after it\nb\n\n<read-files>\nsecond.rs\n</read-files>\n<modified-files>\nthird.rs\n</modified-files>";
        assert_eq!(
            file_lists(&[], Some(earlier)),
            "\n\n<read-files>\nsecond.rs\nfirst.rs\n</read-files>\n<modified-files>\nthird.rs\n</modified-files>"
        );
    }

    fn calling(name: &str, path: &str) -> Message {
        let mut m = Message::assistant("");
        m.tool_calls =
            vec![ca_llm::ToolCall { id: "c".into(), name: name.into(), arguments: format!(r#"{{"path":"{path}"}}"#) }];
        m
    }

    #[test]
    fn the_files_read_and_changed_are_listed_most_recent_first_each_once_and_go_on_in_the_next() {
        let history = vec![
            calling("read_file", "a.rs"),
            calling("read_file", "b.rs"),
            calling("edit_file", "a.rs"),
            calling("read_file", "a.rs"),
            calling("grep", "ignored"),
            calling("write_file", "n.rs"),
        ];
        let lists = file_lists(&history, None);
        assert_eq!(
            lists,
            "\n\n<read-files>\na.rs\nb.rs\n</read-files>\n<modified-files>\nn.rs\na.rs\n</modified-files>"
        );
        // A second summary: the new calls first, then those of the first, without repeats.
        let first = format!("## Goal\nx{lists}\n\nYour working plan as it stands:\n1. y");
        let later = vec![calling("read_file", "c.rs"), calling("read_file", "b.rs")];
        assert_eq!(
            file_lists(&later, Some(&first)),
            "\n\n<read-files>\nb.rs\nc.rs\na.rs\n</read-files>\n<modified-files>\nn.rs\na.rs\n</modified-files>"
        );
        // At most 30 of each, the newest kept.
        let many: Vec<Message> = (0..40).map(|i| calling("read_file", &format!("f{i}.rs"))).collect();
        let paths = file_lists(&many, None);
        assert_eq!(paths.lines().filter(|l| l.ends_with(".rs")).count(), 30);
        assert!(paths.contains("\nf39.rs\n") && paths.contains("\nf10.rs\n") && !paths.contains("\nf9.rs\n"));
        // Nothing read or changed: no lists. A model's copy of the lists is dropped.
        assert_eq!(file_lists(&[Message::user("hi")], None), "");
        assert_eq!(without_file_lists(&format!("## Goal\nx{lists}")), "## Goal\nx");
        assert_eq!(only_modified(), "\n\n<modified-files>\nz.rs\n</modified-files>");
    }

    #[test]
    fn a_change_of_several_files_lists_each_of_them_as_its_result_names_them() {
        let mut call = calling("code_change", "a.rs");
        call.tool_calls[0].arguments = r#"{"action":"rename","symbol":"go","to":"run"}"#.into();
        let result = Message::tool(
            "c",
            "Renamed go to run (x): 3 changes in 2 files.\na.rs: 2\nb.rs: 1\n1 line still has the name go:\nREADME.md:1 go: 4",
        );
        let lists = file_lists(&[call, result], None);
        assert!(lists.contains("a.rs\n") && lists.contains("b.rs\n") && lists.contains("<modified-files>"), "{lists}");
        assert!(!lists.contains("README"), "{lists}");
    }

    fn only_modified() -> String {
        file_lists(&[calling("edit_file", "z.rs")], None)
    }
}
