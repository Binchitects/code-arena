//! `@files` in a message: `@src/parser.rs` sends the file with it, its lines numbered as read_file numbers them;
//! `@src/parser.rs:40-60` (or `#L40-L60`) those lines with three around them; a folder its list; `@"a b.txt"` a
//! name with spaces. Anything that is not a file the tools may read (`@Override`, an email address) stays as typed.
//! A picture, `@sym:NAME` and `@https://…` are [`crate::mention_extras`]'s.

use ca_workspace::Workspace;

/// What a file sends at most, and a message all its files, in characters, where no window says (`attach`). Past
/// it, a file's whole lines are sent, and the rest is read on with `read_file`.
const FILE_CHARS: usize = 60_000;
const MESSAGE_CHARS: usize = 150_000;
/// A file this big sends its first lines and how to read the rest.
const BIG_LINES: usize = 500;

/// A mention found in a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub path: String,
    pub lines: Option<(usize, usize)>,
}

/// The mentions in `text`, in order, each once.
pub fn find(text: &str) -> Vec<Mention> {
    let mut out: Vec<Mention> = Vec::new();
    for raw in raw(text) {
        let m = parse(&raw);
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

/// What is typed after each `@` that begins a mention, in order.
pub(crate) fn raw(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // `@` begins a mention only at the start or after a space: `me@example.com` is an address.
        if chars[i] != '@' || (i > 0 && !chars[i - 1].is_whitespace() && !matches!(chars[i - 1], '(' | '[')) {
            i += 1;
            continue;
        }
        let (raw, next) = if chars.get(i + 1) == Some(&'"') {
            let end = chars[i + 2..].iter().position(|c| *c == '"').map(|p| i + 2 + p);
            match end {
                Some(e) => (chars[i + 2..e].iter().collect::<String>(), e + 1),
                None => {
                    i += 1;
                    continue;
                }
            }
        } else {
            let end = chars[i + 1..]
                .iter()
                .position(|c| c.is_whitespace() || matches!(c, ',' | ')' | ']' | '`' | '"' | '\''))
                .map(|p| i + 1 + p)
                .unwrap_or(chars.len());
            (chars[i + 1..end].iter().collect::<String>(), end)
        };
        i = next;
        let raw = raw.trim_end_matches(['.', ';', '?', '!']).to_string();
        if raw.is_empty() {
            continue;
        }
        out.push(raw);
    }
    out
}

fn parse(raw: &str) -> Mention {
    // path#L40-L60
    if let Some((p, r)) = raw.split_once("#L") {
        let mut it = r.split("-L").chain(r.split('-')).filter_map(|x| x.trim_start_matches('L').parse::<usize>().ok());
        if let Some(a) = it.next() {
            let b = it.next().unwrap_or(a);
            return Mention { path: p.to_string(), lines: Some((a.min(b), a.max(b))) };
        }
    }
    // path:40-60 or path:40
    if let Some((p, r)) = raw.rsplit_once(':')
        && !p.is_empty()
        && !r.is_empty()
        && r.chars().all(|c| c.is_ascii_digit() || c == '-')
    {
        let mut it = r.split('-').filter_map(|x| x.parse::<usize>().ok());
        if let Some(a) = it.next() {
            let b = it.next().unwrap_or(a);
            return Mention { path: p.to_string(), lines: Some((a.min(b), a.max(b))) };
        }
    }
    Mention { path: raw.to_string(), lines: None }
}

/// The files of `from`'s mentions, as they really are.
pub(crate) fn files(from: &str, ws: &Workspace) -> Vec<std::path::PathBuf> {
    find(from).iter().filter_map(|m| ws.resolve(&m.path).ok()).filter(|p| p.is_file()).collect()
}

/// What goes with the message: each mentioned file or folder the tools may read, after the words typed.
pub fn attach(text: &str, ws: &Workspace) -> String {
    expand(text, text, ws, (FILE_CHARS, MESSAGE_CHARS)).0
}

/// What goes with the message, within `(file, message)` characters (a share of the model's window: see
/// `Window::mention_chars`).
pub fn attach_within(text: &str, ws: &Workspace, budget: (usize, usize)) -> String {
    expand(text, text, ws, budget).0
}

/// [`attach_within`] with the mentions taken from `from` alone: the part of the message the person wrote.
pub fn attach_from(text: &str, from: &str, ws: &Workspace, budget: (usize, usize)) -> String {
    expand(text, from, ws, budget).0
}

/// What `attach` sends with the message, each as a chip names it: the path as people read it, a folder's with `/`
/// after it, a range of lines as `:40-60` (`:40` for one). What is not sent (not a file the tools may read, past
/// the message's budget) is not named.
pub fn attached(text: &str, ws: &Workspace) -> Vec<String> {
    expand(text, text, ws, (FILE_CHARS, MESSAGE_CHARS)).1
}

/// Lines `from` to `to` as read_file numbers them: whole lines, as many as the file's share holds, and where to read
/// on when that is not all (`true`).
pub(crate) fn numbered(lines: &[&str], from: usize, to: usize, file_chars: usize) -> (String, bool) {
    let mut numbered = String::new();
    let mut last = from.saturating_sub(1);
    for (i, l) in lines.iter().enumerate().skip(from.saturating_sub(1)).take(to.saturating_sub(from.saturating_sub(1)))
    {
        // A line of a minified file is cut: it would be the whole file.
        let l: String = l.chars().take(2_000).collect();
        let line = format!("{:>6}\t{l}\n", i + 1);
        if numbered.len() + line.len() > file_chars && !numbered.is_empty() {
            break;
        }
        numbered.push_str(&line);
        last = i + 1;
    }
    let cut = last < to;
    if cut {
        numbered.push_str(&format!(
            "… lines {from}-{last} of {} shown; read on with read_file offset {}.\n",
            lines.len(),
            last + 1
        ));
    }
    (numbered, cut)
}

/// The message with what goes with it, and the names of what went.
fn expand(
    text: &str,
    from: &str,
    ws: &Workspace,
    (file_chars, message_chars): (usize, usize),
) -> (String, Vec<String>) {
    let mut names = Vec::new();
    let mut out = String::new();
    let mut budget = message_chars;
    for m in find(from) {
        let Ok(real) = ws.resolve(&m.path) else { continue };
        let shown = ws.display(&real);
        let name = if real.is_dir() {
            format!("{}/", shown.trim_end_matches('/'))
        } else {
            match m.lines {
                Some((a, b)) if a == b => format!("{shown}:{a}"),
                Some((a, b)) => format!("{shown}:{a}-{b}"),
                None => shown.clone(),
            }
        };
        let piece = if real.is_dir() {
            let Ok(rd) = std::fs::read_dir(&real) else { continue };
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if e.path().is_dir() { format!("{n}/") } else { n }
                })
                .filter(|n| n != ".git/")
                .collect();
            names.sort();
            format!("<folder path=\"{shown}\">\n{}\n</folder>", names.join("\n"))
        } else if real.is_file() {
            let Ok(bytes) = std::fs::read(&real) else { continue };
            let Ok((body, _)) = ca_tools::text::decode(&bytes) else { continue };
            let lines: Vec<&str> = body.lines().collect();
            let (from, to, note) = match m.lines {
                Some((a, b)) => (a.saturating_sub(3).max(1), (b + 3).min(lines.len()), String::new()),
                None if lines.len() > BIG_LINES => (
                    1,
                    60,
                    format!("\n(The first 60 of its {} lines: read_file reads the part you need.)", lines.len()),
                ),
                None => (1, lines.len(), String::new()),
            };
            let (numbered, cut) = numbered(&lines, from, to, file_chars);
            let note = if cut { String::new() } else { note };
            format!("<file path=\"{shown}\">\n{numbered}</file>{note}")
        } else {
            continue;
        };
        // A question asked again holds what it sent the first time: that is not sent twice.
        if text.contains(&piece) {
            names.push(name);
            continue;
        }
        if piece.len() > budget {
            out.push_str(&format!(
                "\n\n(@{shown} was not sent: the message's files are past {message_chars} characters.)"
            ));
            continue;
        }
        budget -= piece.len();
        out.push_str("\n\n");
        out.push_str(&piece);
        names.push(name);
    }
    let text = if out.is_empty() { text.to_string() } else { format!("{text}{out}") };
    (text, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_and_what_is_not_one() {
        let ms = find(
            "look at @src/parser.rs:40-60 and @\"my notes.md\", not me@example.com or @Override. Also @src/parser.rs#L3-L5.",
        );
        assert_eq!(ms[0], Mention { path: "src/parser.rs".into(), lines: Some((40, 60)) });
        assert_eq!(ms[1], Mention { path: "my notes.md".into(), lines: None });
        assert_eq!(ms[2], Mention { path: "Override".into(), lines: None });
        assert_eq!(ms[3], Mention { path: "src/parser.rs".into(), lines: Some((3, 5)) });
        assert_eq!(ms.len(), 4);
    }

    #[test]
    fn files_and_folders_go_with_the_message() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join("src")).expect("mkdir");
        std::fs::write(d.path().join("src/a.rs"), (1..=20).map(|i| format!("l{i}\n")).collect::<String>())
            .expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let t = attach("why @src/a.rs:10-11 and @src and @Override?", &ws);
        assert!(t.starts_with("why @src/a.rs:10-11 and @src and @Override?\n\n<file path=\"src/a.rs\">\n     7\tl7\n"));
        assert!(t.contains("    14\tl14\n</file>"));
        assert!(!t.contains("l15"));
        assert!(t.contains("<folder path=\"src\">\na.rs\n</folder>"));
        assert_eq!(attach("nothing here", &ws), "nothing here");
        assert_eq!(attach("not @../../etc/passwd", &ws), "not @../../etc/passwd");
    }

    #[test]
    fn what_went_is_named_as_a_chip_names_it() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join("src")).expect("mkdir");
        std::fs::write(d.path().join("src/a.rs"), "one\ntwo\n").expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let names = attached("see @src/a.rs:2 @src/a.rs:1-2 @src @src/a.rs @gone.rs @Override @../../etc/passwd", &ws);
        assert_eq!(names, ["src/a.rs:2", "src/a.rs:1-2", "src/", "src/a.rs"]);
        // A file outside the folders the tools may read stays as typed, and is not named.
        let out = tempfile::tempdir().expect("temp");
        std::fs::write(out.path().join("b.txt"), "x").expect("write");
        let whole = format!("@{}", out.path().join("b.txt").display());
        assert!(attached(&whole, &ws).is_empty());
        assert!(attached("nothing", &ws).is_empty());
    }

    #[test]
    fn a_big_file_sends_the_lines_its_share_of_the_window_holds_and_names_where_to_read_on() {
        let d = tempfile::tempdir().expect("temp");
        // 100 KB: 1,400 lines of about 72 characters.
        let body: String = (1..=1_400)
            .map(|i| format!("let value_{i:04} = compute({i}) + offset_of_the_{i}_th_item_in_the_list;\n"))
            .collect();
        assert!(body.len() > 95_000);
        std::fs::write(d.path().join("big.rs"), &body).expect("write");
        std::fs::write(d.path().join("mid.rs"), body.lines().take(300).map(|l| format!("{l}\n")).collect::<String>())
            .expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let small = crate::Window::new(Some(16_384), Some(4_096), Some(80), 25);
        let (file, message) = small.mention_chars();
        let t = attach_within("see @mid.rs", &ws, small.mention_chars());
        let sent = t.len() - "see @mid.rs".len();
        assert!(sent <= file + 300, "{sent} of {file}");
        let last: usize =
            t.lines().filter_map(|l| l.split('\t').next()?.trim().parse::<usize>().ok()).max().expect("lines");
        assert!(last < 300, "a part of it: {last}");
        assert!(
            t.contains(&format!("… lines 1-{last} of 300 shown; read on with read_file offset {}.\n</file>", last + 1)),
            "{}",
            &t[t.len() - 200..]
        );
        assert!(t.contains("     1\tlet value_0001"), "whole lines from the first");
        // A big file (over 500 lines) sends its first 60, as it did, and the note that says so.
        let big = attach_within("see @big.rs", &ws, small.mention_chars());
        assert!(
            big.contains("(The first 60 of its 1400 lines: read_file reads the part you need.)") && big.len() < message
        );
        // A window of 131K sends more than the 16,000 characters of a result's old budget.
        let roomy = crate::Window::new(Some(131_000), Some(32_768), Some(80), 25);
        let t = attach_within("see @mid.rs", &ws, roomy.mention_chars());
        assert!(t.len() > 16_000 && !t.contains("shown; read on"), "{}", t.len());
        // The message's share: a second file past it is not sent, and says so.
        let two = attach_within("@mid.rs and @mid.rs:1-300 and @big.rs:1-1000", &ws, (8_000, 12_000));
        assert!(two.contains("was not sent: the message's files are past 12000 characters."), "{}", two.len());
        // `attach` keeps its old reach for what has no window.
        assert!(attach("see @mid.rs", &ws).len() > 20_000);
    }
}
