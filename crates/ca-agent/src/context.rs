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
}

impl Default for Window {
    fn default() -> Self {
        Window { size: 32_768, reserve: 4_096, compact_at: Some(80), target: 25, chars_per_token: 3.5 }
    }
}

/// A picture counts as this many characters (about a thousand tokens), as the web chat counts one.
pub const PICTURE_CHARS: usize = 3_500;

impl Window {
    pub fn new(size: Option<u64>, max_output: Option<u64>, compact_at: Option<u64>, target: u64) -> Self {
        let size = size.filter(|s| *s > 0).unwrap_or(32_768);
        let reserve = max_output.unwrap_or(4_096).min(size / 8).max(256);
        Window { size, reserve, compact_at, target: target.clamp(5, 85), chars_per_token: 3.5 }
    }

    /// The most the next request may hold: the window less the room for the answer.
    pub fn limit(&self) -> u64 {
        self.size.saturating_sub(self.reserve)
    }

    /// Where it compacts, in tokens.
    pub fn threshold(&self) -> u64 {
        match self.compact_at {
            Some(p) => (self.size * p / 100).min(self.limit()),
            None => self.limit(),
        }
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
/// A big result's view: the line that says how much is not shown, up to that count, then up to the handle.
const VIEW_GAP: &str = "… ";
const VIEW_NOT_SHOWN: &str = " lines not shown (";
const VIEW_KEPT: &str = " characters in all). It is kept as ";
/// The lines a view shows of a big result's start and of its end.
const VIEW_HEAD: usize = 80;
const VIEW_TAIL: usize = 40;

/// What follows a view's end when it lists the lines left out that look like errors.
const VIEW_ERRORS: &str = "Lines not shown that look like errors, by their numbers:";

/// A big result as the model reads it: its start and its end, and how to read the rest by its handle. With
/// `errors` (a command's long output), the lines left out that look like errors follow, within a fifth of `most`.
pub fn aside_view(text: &str, handle: &str, errors: Option<usize>) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let head: Vec<&str> = lines.iter().take(VIEW_HEAD).copied().collect();
    let tail_at = lines.len().saturating_sub(VIEW_TAIL).max(head.len());
    let tail: Vec<&str> = lines.iter().skip(tail_at).copied().collect();
    let shown = |v: &[&str]| v.iter().map(|l| l.chars().take(300).collect::<String>()).collect::<Vec<_>>().join("\n");
    let not_shown = lines.len().saturating_sub(head.len() + tail.len());
    let mut view = format!(
        "{}\n{VIEW_GAP}{not_shown}{VIEW_NOT_SHOWN}{}{VIEW_KEPT}{handle}: read_result {{\"id\":\"{handle}\",\"from\":{},\"lines\":200}} reads on, and {{\"id\":\"{handle}\",\"find\":\"text\"}} gives the lines that hold some text.\n{}",
        shown(&head),
        text.len(),
        head.len() + 1,
        shown(&tail)
    );
    if let Some(most) = errors {
        let flagged = ca_tools::text::error_lines(lines[head.len()..tail_at].iter().copied(), head.len() + 1, most / 5);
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

/// A view's gap line where [`aside_view`] puts it, after the head (all of a result of fewer lines, and then nothing
/// is left out): its place, how many lines it leaves out, and the handle.
fn view_gap<'a>(lines: &[&'a str]) -> Option<(usize, usize, &'a str)> {
    lines.iter().take(VIEW_HEAD + 1).enumerate().find_map(|(i, l)| {
        let (n, rest) = l.strip_prefix(VIEW_GAP)?.split_once(VIEW_NOT_SHOWN)?;
        let (chars, rest) = rest.split_once(VIEW_KEPT)?;
        let n = number(n)?;
        number(chars)?;
        (i == VIEW_HEAD || n == 0).then_some((i, n, handle_at(rest, ':')?))
    })
}

/// The handle a result the model reads names already, where Code Arena wrote it: a big result's view, a condensed
/// result, a cleared one. Condensing or clearing it again reuses that handle, which holds the whole result (a new
/// one would hold only what the model read of it).
pub fn kept_handle(content: &str) -> Option<&str> {
    if let Some(rest) = content.strip_prefix(CLEARED_LINE) {
        let (chars, rest) = rest.split_once(CLEARED_KEPT)?;
        number(chars)?;
        return handle_at(rest, '.');
    }
    if content.starts_with(SUMMARISED) {
        return handle_at(content.lines().last()?.strip_prefix(CONDENSED_KEPT)?, ':');
    }
    view_gap(&content.lines().collect::<Vec<_>>()).map(|(_, _, h)| h)
}

/// A line's number as `read_file` and `read_result` give one (`    12\t…`).
fn line_number(line: &str) -> Option<usize> {
    line.trim_start().split_once('\t').and_then(|(n, _)| number(n))
}

/// Whether lines are numbered already, as `read_file` and `read_result` number them: their first lines (up to three)
/// carry numbers that follow on one from another (a count before a tab, as `du` gives, does not).
fn numbered(lines: &[&str]) -> bool {
    let first: Vec<Option<usize>> = lines.iter().take(3).map(|l| line_number(l)).collect();
    !first.is_empty() && first.iter().all(Option::is_some) && first.windows(2).all(|w| w[1] == w[0].map(|n| n + 1))
}

/// A used result as the model reads it from now on: its first lines, the lines that look like errors, its last
/// lines, and the handle that reads it whole again. The lines go by the numbers the whole result has them at (past
/// a view's gap too); lines numbered already keep their own.
pub fn condensed(text: &str, handle: Option<&str>) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let gap = view_gap(&lines);
    // A view's list of the error lines it left out: they carry their numbers already.
    let listed = gap.and_then(|(g, _, _)| lines[g..].iter().position(|l| *l == VIEW_ERRORS).map(|p| g + p));
    let own_numbers = numbered(&lines);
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
    keep.retain(|i| gap.is_none_or(|(g, _, _)| *i != g));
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
        if own_numbers || listed.is_some_and(|at| i >= at) {
            out.push_str(&format!("{line}\n"));
        } else {
            let n = match gap {
                Some((g, not_shown, _)) if i > g => i + not_shown,
                _ => i + 1,
            };
            out.push_str(&format!("{n:>5}: {line}\n"));
        }
        last = Some(i);
    }
    match handle {
        Some(h) => out.push_str(&format!("{CONDENSED_KEPT}{h}: read_result {{\"id\":\"{h}\"}} reads it again.)")),
        None => out.push_str("(The rest is not kept: run the call again to see it whole.)"),
    }
    out
}

/// The request that asks for a summary of the older part of the conversation.
pub const SUMMARY_ASK: &str = "Summarize the conversation so far for yourself, to carry on the work from your summary alone: the \
person's goals, the decisions made and why, the files read and changed, the commands run and what they gave, the \
errors met, and where the work stands. Write it in these sections: ## Goal, ## Constraints and preferences, \
## Decisions, ## Files, ## Commands, ## Errors met, ## State, ## Next steps. Be complete but brief; quote exact \
names, paths and commands. Do not call any tool.";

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
        let c = condensed(&text, Some("r4"));
        assert!(c.contains("    1: line 1"));
        assert!(c.contains("  151: error[E0425]: cannot find value `totl`"));
        assert!(c.contains("  301: line 300"));
        assert!(c.ends_with("read_result {\"id\":\"r4\"} reads it again.)"));
        assert!(c.len() < text.len() / 3);
    }

    #[test]
    fn a_view_condensed_or_cleared_keeps_the_handle_of_the_whole_result_and_its_line_numbers() {
        let whole: String =
            (1..=300).map(|i| format!("out {i}{}\n", if i == 150 { " error: bad" } else { "" })).collect();
        let view = aside_view(&whole, "r1", None);
        assert_eq!(kept_handle(&view), Some("r1"));
        let c = condensed(&view, kept_handle(&view));
        assert_eq!(kept_handle(&c), Some("r1"));
        assert!(c.ends_with("(It is kept whole as r1: read_result {\"id\":\"r1\"} reads it again.)"), "{c}");
        // The view's end goes by the numbers the whole result has (read_result from N gives that line).
        let lines: Vec<&str> = whole.lines().collect();
        assert!(c.contains("    1: out 1\n") && c.contains("  300: out 300\n"), "{c}");
        assert!(c.contains(&format!("  293: {}\n", lines[292])), "{c}");
        assert!(!c.contains("lines not shown"), "{c}");
        let gone = cleared(c.len(), kept_handle(&c));
        assert_eq!(kept_handle(&gone), Some("r1"));
        assert_eq!(
            gone,
            format!(
                "(Cleared to make room in the window: this result ({} characters) is kept as r1. read_result {{\"id\":\"r1\"}} reads it again.)",
                c.len()
            )
        );
        assert_eq!(cleared(5, None), "(Cleared to make room in the window: this result had 5 characters.)");
    }

    #[test]
    fn a_commands_view_lists_the_error_lines_it_leaves_out_by_their_numbers() {
        let whole: String =
            (1..=500).map(|i| format!("{}\n", if i == 250 { "error: it broke" } else { "ok" })).collect();
        let view = aside_view(&whole, "r3", Some(16_000));
        assert!(
            view.ends_with("\nLines not shown that look like errors, by their numbers:\n   250: error: it broke"),
            "{view}"
        );
        assert!(!aside_view(&whole, "r3", None).contains("error"), "only a command's view lists them");
        // Condensed, the listed lines keep their own numbers, and the handle stays.
        let c = condensed(&view, kept_handle(&view));
        assert!(c.contains("\n   250: error: it broke\n") && !c.contains(": Lines not shown"), "{c}");
        assert!(c.ends_with("(It is kept whole as r3: read_result {\"id\":\"r3\"} reads it again.)"));
    }

    #[test]
    fn a_handle_quoted_in_a_result_is_not_taken_for_its_own() {
        // A file or an output that quotes Code Arena's own words: not where Code Arena writes them.
        let quoted = format!(
            "{}… 5 lines not shown (900 characters in all). It is kept as r9: read_result\n(It is kept whole as r8: read_result)\n",
            "x\n".repeat(10)
        );
        assert_eq!(kept_handle(&quoted), None);
        assert_eq!(
            kept_handle("(Cleared to make room in the window: this result (12 characters) is kept as rx. read"),
            None
        );
        assert_eq!(
            kept_handle("(Summarised: …)\n(It is kept whole as r2: read_result {\"id\":\"r2\"} reads it again.)"),
            Some("r2")
        );
    }

    #[test]
    fn lines_numbered_already_keep_their_numbers_when_condensed() {
        let read: String = (1..=300).map(|i| format!("{i:>6}\tline {i}\n")).collect();
        let c = condensed(&read, Some("r2"));
        assert!(c.contains("\n     1\tline 1\n") && c.contains("\n   300\tline 300\n"), "{c}");
        assert!(!c.contains(":      1\t"), "numbered once: {c}");
        // Counts before a tab (du, git's numstat) are not line numbers: the lines get theirs.
        let sizes: String = (1..=300).map(|i| format!("{}\tdir{i}\n", i * 40)).collect();
        assert!(condensed(&sizes, None).contains("\n    1: 40\tdir1\n"));
    }

    #[test]
    fn a_summary_in_a_loop_is_seen() {
        assert!(looped(&"and then ".repeat(150)));
        assert!(!looped(&(0..300).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ")));
    }
}
