//! What a command line's exit code says of the checks in it. A shell gives one code for the whole line: `cargo test |
//! tail` gives the pager's, `cargo test; echo done` the last command's, `cargo test || true` none at all. A check
//! counts as passed only where its own success is the only way to a 0, and as failed only where the code can be its own.
//! The line is read, never run, and what is not understood is said not to be known.

use super::known::bare;

/// A command of a line: its words with the quotes off, and what a heredoc gives it to read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Part {
    pub words: Vec<String>,
    pub stdin: String,
    /// The folder a `cd` before it went to, as written; "" for where the line starts.
    pub dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    Start,
    And,
    Or,
}

/// `a | b`, after what joins it to the pipeline before.
#[derive(Debug, Clone)]
struct Pipeline {
    join: Join,
    parts: Vec<Part>,
}

#[derive(Debug, Clone, Default)]
struct Statement {
    all: Vec<Pipeline>,
    background: bool,
}

/// How a line's checks went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judged {
    /// There is no check in it.
    None,
    Passed,
    Failed,
    /// There is one, and the code is not its own (a pipe, a command after it), or it never ran.
    Unknown,
}

/// The codes that say a program could not be started: 126 and 127 of a shell, 9009 of Windows'.
fn never_ran(code: i64) -> bool {
    matches!(code, 126 | 127 | 9009)
}

/// The words of a shell's own before a command, after which its code is not simply the line's.
const TURNS: &[&str] = &["!", "if", "elif", "then", "else", "while", "until", "do", "{"];

/// `|| exit 1`: the line ends there, with a failure.
fn gives_up(p: &Pipeline) -> bool {
    let words = p.parts.first().map(|p| p.words.as_slice()).unwrap_or_default();
    p.join == Join::Or
        && p.parts.len() == 1
        && matches!(words, [w, n] if w == "exit" && n.parse::<i64>().is_ok_and(|n| n != 0))
}

/// The words, operators and heredocs of a line.
enum Token {
    Word(String),
    Op(&'static str),
    Heredoc(String),
}

fn tokens(line: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let c: Vec<char> = line.chars().collect();
    let (mut i, mut word, mut open) = (0, String::new(), false);
    // The heredocs whose text begins on the next line: the word that ends each.
    let mut waits: Vec<String> = Vec::new();
    let end = |word: &mut String, open: &mut bool, out: &mut Vec<Token>| {
        if *open {
            out.push(Token::Word(std::mem::take(word)));
            *open = false;
        }
    };
    while i < c.len() {
        let next = c.get(i + 1).copied();
        match c[i] {
            '\\' if next == Some('\n') => i += 1,
            // A shell's escape; a Windows path's separator stays.
            '\\' if next.is_some_and(|n| !n.is_ascii_alphanumeric() && n != '.' && n != '_') => {
                word.extend(next);
                open = true;
                i += 1;
            }
            q @ ('\'' | '"') => {
                open = true;
                i += 1;
                while i < c.len() && c[i] != q {
                    if q == '"' && c[i] == '\\' && c.get(i + 1).is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`')) {
                        i += 1;
                    }
                    word.push(c[i]);
                    i += 1;
                }
            }
            '#' if !open => {
                while i + 1 < c.len() && c[i + 1] != '\n' {
                    i += 1;
                }
            }
            '\n' => {
                end(&mut word, &mut open, &mut out);
                for ends in std::mem::take(&mut waits) {
                    let mut text = String::new();
                    while i + 1 < c.len() {
                        let from = i + 1;
                        let to = (from..c.len()).find(|k| c[*k] == '\n').unwrap_or(c.len());
                        let l: String = c[from..to].iter().collect();
                        i = to;
                        if l.trim() == ends {
                            break;
                        }
                        text.push_str(&l);
                        text.push('\n');
                    }
                    out.push(Token::Heredoc(text));
                }
                out.push(Token::Op(";"));
            }
            ' ' | '\t' | '\r' => end(&mut word, &mut open, &mut out),
            '(' | ')' if !open || c[i] == ')' => end(&mut word, &mut open, &mut out),
            ';' => {
                end(&mut word, &mut open, &mut out);
                out.push(Token::Op(";"));
            }
            '&' if next == Some('&') => {
                end(&mut word, &mut open, &mut out);
                out.push(Token::Op("&&"));
                i += 1;
            }
            '|' if next == Some('|') => {
                end(&mut word, &mut open, &mut out);
                out.push(Token::Op("||"));
                i += 1;
            }
            '|' => {
                end(&mut word, &mut open, &mut out);
                out.push(Token::Op("|"));
                i += usize::from(next == Some('&'));
            }
            // `&>file` and `>&2` are redirections, a `&` alone the background.
            '&' if next != Some('>') => {
                end(&mut word, &mut open, &mut out);
                out.push(Token::Op("&"));
            }
            '<' if next == Some('<') && c.get(i + 2) != Some(&'<') => {
                end(&mut word, &mut open, &mut out);
                i += 2;
                while c.get(i).is_some_and(|x| matches!(x, '-' | ' ')) {
                    i += 1;
                }
                let mut ends = String::new();
                while c.get(i).is_some_and(|x| !x.is_whitespace() && !matches!(x, ';' | '|' | '&' | ')')) {
                    if !matches!(c[i], '\'' | '"' | '\\') {
                        ends.push(c[i]);
                    }
                    i += 1;
                }
                waits.push(ends);
                continue;
            }
            '>' | '<' | '&' => {
                // A redirection: the file (or `&1`) it names is not the command's.
                if open && word.chars().all(|x| x.is_ascii_digit()) {
                    word.clear();
                    open = false;
                }
                end(&mut word, &mut open, &mut out);
                while c.get(i).is_some_and(|x| matches!(x, '>' | '<' | '&' | ' ')) {
                    i += 1;
                }
                let mut quote = None;
                while let Some(x) = c.get(i) {
                    match quote {
                        Some(q) if *x == q => quote = None,
                        Some(_) => {}
                        None if matches!(x, '\'' | '"') => quote = Some(*x),
                        None if x.is_whitespace() || matches!(x, ';' | '|' | '&' | ')') => break,
                        None => {}
                    }
                    i += 1;
                }
                continue;
            }
            x => {
                word.push(x);
                open = true;
            }
        }
        i += 1;
    }
    end(&mut word, &mut open, &mut out);
    out
}

fn statements(line: &str) -> Vec<Statement> {
    let mut out: Vec<Statement> = Vec::new();
    let mut now = Statement::default();
    let mut join = Join::Start;
    let mut parts: Vec<Part> = vec![Part::default()];
    let close = |now: &mut Statement, parts: &mut Vec<Part>, join: Join| {
        let done = std::mem::replace(parts, vec![Part::default()]);
        if done.iter().any(|p| !p.words.is_empty()) {
            now.all.push(Pipeline { join, parts: done });
        }
    };
    for t in tokens(line) {
        match t {
            Token::Word(w) => parts.last_mut().map(|p| p.words.push(w)).unwrap_or_default(),
            Token::Heredoc(text) => {
                // Its command is the last with words: the line was ended before the text began.
                let at = parts.iter_mut().rev().find(|p| !p.words.is_empty());
                if let Some(p) = at {
                    p.stdin = text;
                }
            }
            Token::Op("|") => parts.push(Part::default()),
            Token::Op(op @ ("&&" | "||")) => {
                close(&mut now, &mut parts, join);
                join = if op == "&&" { Join::And } else { Join::Or };
            }
            Token::Op(op) => {
                close(&mut now, &mut parts, join);
                join = Join::Start;
                now.background = op == "&";
                if !now.all.is_empty() {
                    out.push(std::mem::take(&mut now));
                }
                now = Statement::default();
            }
        }
    }
    close(&mut now, &mut parts, join);
    if !now.all.is_empty() {
        out.push(now);
    }
    // Where each runs: the last `cd` before it.
    let mut dir = String::new();
    for p in out.iter_mut().flat_map(|s| &mut s.all).flat_map(|p| &mut p.parts) {
        if matches!(p.words.first().map(String::as_str), Some("cd" | "pushd" | "Set-Location")) {
            if let Some(to) = p.words.iter().skip(1).find(|w| !w.starts_with('-')) {
                dir = if dir.is_empty() || to.starts_with('/') { to.clone() } else { format!("{dir}/{to}") };
            }
        } else {
            p.dir.clone_from(&dir);
        }
    }
    out
}

/// The commands of a line, in order.
pub fn parts(line: &str) -> Vec<Part> {
    statements(line).into_iter().flat_map(|s| s.all).flat_map(|p| p.parts).collect()
}

/// The line another shell is given to run: `bash -c "…"`, `cmd /c …`.
fn inner(words: &[String]) -> Option<String> {
    let words = bare(words);
    let name = super::known::program(words.first()?);
    let at = |is: &dyn Fn(&str) -> bool| words.iter().skip(1).position(|w| is(w)).map(|i| i + 2);
    match name.as_str() {
        "sh" | "bash" | "zsh" | "dash" => {
            let i = at(&|w| w.starts_with('-') && !w.starts_with("--") && w.ends_with('c'))?;
            words.get(i).cloned()
        }
        "cmd" => Some(words.get(at(&|w| w.eq_ignore_ascii_case("/c"))?..)?.join(" ")),
        "pwsh" | "powershell" => {
            let i = at(&|w| w.eq_ignore_ascii_case("-command") || w.eq_ignore_ascii_case("-c"))?;
            Some(words.get(i..)?.join(" "))
        }
        _ => None,
    }
}

/// How the checks of `line` went, by its exit code (`None`: it was stopped, on its time limit or by a signal).
/// `is`: whether a command is a check.
pub fn judge(line: &str, code: Option<i64>, is: &dyn Fn(&Part) -> bool) -> Judged {
    let all = statements(line);
    let sets = |what: &dyn Fn(&str, Option<&String>) -> bool| {
        all.iter().flat_map(|s| &s.all).flat_map(|p| &p.parts).any(|p| {
            p.words.first().is_some_and(|w| w == "set")
                && p.words.iter().enumerate().skip(1).any(|(i, w)| what(w, p.words.get(i + 1)))
        })
    };
    let short = |w: &str, c: char| w.starts_with('-') && !w.starts_with("--") && w.contains(c);
    let stops = sets(&|w, _| short(w, 'e'));
    let pipefail = sets(&|w, next| short(w, 'o') && next.is_some_and(|n| n == "pipefail"));
    let passed = code == Some(0);
    let (mut any, mut good, mut bad) = (false, true, false);
    let last_statement = all.len().saturating_sub(1);
    for (si, s) in all.iter().enumerate() {
        for (pi, p) in s.all.iter().enumerate() {
            for (ci, part) in p.parts.iter().enumerate() {
                // `! cargo test`: a check whose code says the opposite; `if cargo test`: one the line goes on from.
                let turns = part.words.iter().take_while(|w| TURNS.contains(&w.as_str())).count();
                let turned = turns > 0;
                let bare = Part { words: part.words[turns..].to_vec(), ..part.clone() };
                let part = if turned { &bare } else { part };
                // The line another shell runs is judged on its own, and stands here for what it gave.
                let sub = inner(&part.words).map(|l| judge(&l, code, is));
                match sub {
                    Some(Judged::None) => continue,
                    None if !is(part) => continue,
                    _ => {}
                }
                any = true;
                let mut after = &s.all[pi + 1..];
                // `cargo test || exit 1`: the line goes no further with a failure.
                let mut last = si == last_statement;
                if let Some((end, before)) = after.split_last()
                    && gives_up(end)
                {
                    (after, last) = (before, true);
                }
                let own =
                    !s.background && !turned && (ci + 1 == p.parts.len() || pipefail) && sub != Some(Judged::Unknown);
                good &= own && (last || stops) && p.join != Join::Or && after.iter().all(|a| a.join == Join::And);
                // A failure is this one's own where nothing after it could give the code but on its success.
                bad |= own && (last || stops) && after.iter().all(|a| a.join == Join::And);
            }
        }
    }
    match code {
        _ if !any => Judged::None,
        Some(c) if never_ran(c) => Judged::Unknown,
        _ if passed && good => Judged::Passed,
        _ if !passed && bad => Judged::Failed,
        _ => Judged::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_check::known::{Known, known};

    fn of(line: &str, code: i64) -> Judged {
        judge(line, Some(code), &|p| known(bare(&p.words)) == Known::Check)
    }

    #[test]
    fn a_check_whose_code_is_the_lines_passes_or_fails() {
        for l in [
            "cargo test",
            "cd x && cargo test",
            "cd x; cargo test",
            "RUST_LOG=debug cargo test 2>&1",
            "cargo fmt --check && cargo test > out.txt 2>&1",
            "cargo test && echo ok",
            "set -e\ncargo test\necho ok",
            "cargo test || exit 1",
            "cargo test || exit 1; echo ok",
            "set -euo pipefail; cargo test | tail -5",
            "(cd web && npm test)",
            "bash -lc 'cd a && cargo test'",
            "echo 'a | b; c' && cargo test",
            "cargo test # | tail",
            "cat <<'EOF' > a.txt\nmake; ls | x\nEOF\ncargo test",
            "cargo \\\n  test",
        ] {
            assert_eq!(of(l, 0), Judged::Passed, "{l}");
            assert_eq!(of(l, 1), Judged::Failed, "{l}");
        }
    }

    #[test]
    fn a_hidden_code_is_not_known() {
        for l in [
            "cargo test | tail -5",
            "cargo test 2>&1 | tee out",
            "cargo test |& tail",
            "cargo test; echo done",
            "cargo test\necho $?",
            "cargo test &",
            "! cargo test",
            "bash -c 'cargo test | tail'",
        ] {
            assert_eq!(of(l, 0), Judged::Unknown, "{l}");
            assert_eq!(of(l, 1), Judged::Unknown, "{l}");
        }
        for l in ["if cargo test; then echo ok; fi", "for f in a b; do cargo test $f; done", "{ cargo test; }"] {
            assert_eq!(of(l, 0), Judged::Unknown, "{l}");
        }
        assert_eq!(of("cargo test || true", 0), Judged::Unknown);
        assert_eq!(of("cargo test || exit 0", 0), Judged::Unknown);
        assert_eq!(of("ls || cargo test", 0), Judged::Unknown, "it may not have run");
        assert_eq!(of("ls || cargo test", 1), Judged::Failed);
        // One of two is hidden.
        assert_eq!(of("cargo test | tail; cargo clippy", 0), Judged::Unknown);
    }

    #[test]
    fn a_program_that_never_started_and_a_stopped_one() {
        assert_eq!(of("pytest", 127), Judged::Unknown);
        assert_eq!(of("pytest", 9009), Judged::Unknown);
        let is = |p: &Part| known(bare(&p.words)) == Known::Check;
        assert_eq!(judge("cargo test", None, &is), Judged::Failed, "stopped on its limit");
    }

    #[test]
    fn a_line_with_no_check_is_none() {
        for l in
            ["ls", "echo cargo test", "echo 'x' > cargo", "cat <<X\ncargo test\nX", "", "git commit -m 'make test'"]
        {
            assert_eq!(of(l, 0), Judged::None, "{l}");
        }
    }

    #[test]
    fn the_folder_and_the_text_read_go_with_the_command() {
        let p = parts("cd a && cd b && python3 - <<'E'\nimport x\nE\nls");
        assert_eq!((p[2].dir.as_str(), p[2].stdin.as_str()), ("a/b", "import x\n"));
        assert_eq!(p[3].words, ["ls"]);
        assert_eq!(parts("sh 'a b' \"c \\\" d\" .\\x\\y.exe")[0].words, ["sh", "a b", "c \" d", ".\\x\\y.exe"]);
    }
}
