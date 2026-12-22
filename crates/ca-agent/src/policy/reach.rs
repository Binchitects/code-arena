//! What a command line is seen to run, for a deny rule: each command in it as it is written, and again as the
//! program that runs in the end, past what starts it (`env`, `timeout`, `xargs`, `find -exec`), the shell's own words
//! and grouping, variables set and redirects before it, and quotes and escapes in its name. It is read with the
//! scanner and the table of wrappers the check for root uses. More is looked at than runs (a branch never taken), and
//! what is put together only as the line runs (`$X y`, `$(echo rm) y`, a script in a file) is not seen: this narrows
//! what slips by, and the sandbox is the boundary. Allow rules never use it.

use std::collections::HashSet;

use super::{
    MOST_NESTED, MOST_WRAPPERS, Reading, SHELL_WORDS, SHELLS, Word, base_name, by_name, elevator, is_name, past_flags,
    past_wrapper, reading_limit, scan, scan_as, shell_script, shell_words, wildcard, wrapper,
};

/// The longest command an "always" for exactly that command is offered for: the question shows it whole.
pub(super) const SHOWN_WHOLE: usize = 300;

/// The commands a line is seen to run, each as a rule's pattern may name it.
#[derive(Debug)]
pub(super) struct Reach {
    commands: Vec<String>,
    /// Nested or repeated past the bound, so that what runs is not known.
    too_deep: bool,
    /// What may still be read, in bytes.
    left: usize,
    /// What waits to be read, with how deep it was found, and what was already.
    waiting: Vec<(String, u8)>,
    seen: HashSet<String>,
}

pub(super) fn reach(command: &str) -> Reach {
    let mut r = Reach {
        commands: Vec::new(),
        too_deep: false,
        left: reading_limit(command),
        waiting: Vec::new(),
        seen: HashSet::new(),
    };
    r.later(command.to_string(), 0);
    while let Some((text, depth)) = r.waiting.pop() {
        if r.too_deep {
            break;
        }
        r.read(&text, depth);
    }
    r
}

impl Reach {
    pub(super) fn too_deep(&self) -> bool {
        self.too_deep
    }

    /// Whether a deny rule's pattern names one of the commands. The program is compared in lower case too, as some
    /// systems and shells find it in any case.
    pub(super) fn refused_by(&self, pattern: &str) -> bool {
        let end = pattern.find(char::is_whitespace).unwrap_or(pattern.len());
        let lower = pattern[..end].to_lowercase() + &pattern[end..];
        self.too_deep || self.commands.iter().any(|c| wildcard(pattern, c) || (lower != pattern && wildcard(&lower, c)))
    }

    /// Whether `bytes` more may be read.
    fn spend(&mut self, bytes: usize) -> bool {
        match self.left.checked_sub(bytes + 1) {
            Some(left) if !self.too_deep => self.left = left,
            _ => self.too_deep = true,
        }
        !self.too_deep
    }

    /// A command as a pattern may name it.
    fn keep(&mut self, command: String) {
        if self.spend(command.len()) {
            self.commands.push(command);
        }
    }

    /// A text that runs as a command line, to be read once.
    fn later(&mut self, text: String, depth: u8) {
        if depth > MOST_NESTED {
            self.too_deep = true;
        }
        if !text.trim().is_empty() && self.spend(text.len()) && !self.seen.contains(&text) {
            self.seen.insert(text.clone());
            self.waiting.push((text, depth));
        }
    }

    fn read(&mut self, text: &str, depth: u8) {
        // As every shell's lines are parted, the text of a here-document and a comment too: by the parts as written.
        let s = scan(text);
        self.keep(text.trim().to_string());
        for part in &s.parts {
            self.keep(part.clone());
            if let Some(named) = by_name(part) {
                self.keep(named);
            }
        }
        for inner in s.inner {
            self.later(inner, depth + 1);
        }
        // And as sh reads them. cmd.exe, which may be the shell on Windows, has no comments.
        let comments: &[bool] = if cfg!(windows) { &[true, false] } else { &[true] };
        for &comments in comments {
            let s = scan_as(text, Reading { cmd: false, shell: true, comments });
            for inner in s.inner {
                self.later(inner, depth + 1);
            }
            for (at, body) in s.bodies {
                // The text of a here-document runs where a shell reads it, itself or at the end of its pipe.
                let piped = s.ops.get(at).is_some_and(|op| op.starts_with('|') && op != "||");
                if s.parts[at..].iter().take(1 + usize::from(piped)).any(|p| reads_commands(p)) {
                    self.later(body, depth + 1);
                }
            }
            for (i, part) in s.parts.iter().enumerate() {
                let from = i.checked_sub(1).filter(|&f| matches!(s.ops[f].as_str(), "|" | "|&")).map(|f| &s.parts[f]);
                self.part(part, from.map(String::as_str), depth);
                if self.too_deep {
                    return;
                }
            }
        }
    }

    /// One part of a line: a program begins it, and stands after each parenthesis, brace and word of the shell's own.
    /// `from` is the part whose output it reads.
    fn part(&mut self, part: &str, from: Option<&str>, depth: u8) {
        let (w, texts) = shell_words(part);
        let mut opens = true;
        let mut i = 0;
        while let Some(word) = w.get(i) {
            i += 1;
            if word.mark {
                // `name=(…)` lists words, and a program may still follow it.
                let list = word.text == "("
                    && i > 1
                    && w[i - 2].end == word.start
                    && !w[i - 2].quoted
                    && w[i - 2].text.ends_with('=');
                if list {
                    i += w[i..].iter().position(|w| w.mark && w.text == ")").map_or(w.len() - i, |n| n + 1);
                } else {
                    opens = true;
                }
                continue;
            }
            let block = !word.quoted && word.text.starts_with('{');
            if block && word.text == "{" {
                opens = true;
                continue;
            }
            // PowerShell's `{rm x}`, and `{rm,x}`, which bash makes into the words `rm x`.
            if block && !word.text.ends_with('}') {
                let to = w[i..].iter().find(|w| w.mark).map_or(part.len(), |m| m.start);
                self.later(part[word.start + 1..to].to_string(), depth + 1);
            } else if block && opens && word.text.contains(',') {
                let to = w[i..].iter().find(|w| w.mark).map_or(part.len(), |m| m.start);
                let list = word.text[1..word.text.len() - 1].replace(',', " ");
                self.later(format!("{list} {}", &part[word.end..to]), depth + 1);
            }
            if !opens {
                continue;
            }
            if !word.quoted && SHELL_WORDS.contains(&word.text.as_str()) {
                // What follows these is a name, or words to go through.
                opens = !matches!(word.text.as_str(), "for" | "select" | "case" | "function" | "in");
                continue;
            }
            if assigns(&word.text) {
                continue;
            }
            opens = false;
            let end = w[i..].iter().position(|w| w.mark).map_or(w.len(), |n| i + n);
            self.program(&w[i - 1..end], part, from, &texts, depth);
        }
    }

    /// The program that begins `w`, and the one it runs, and so on to the last.
    fn program(&mut self, w: &[Word], part: &str, from: Option<&str>, texts: &[String], depth: u8) {
        let words: Vec<&str> = w.iter().map(|w| w.text.as_str()).collect();
        let join = |from: usize| words.get(from..).unwrap_or_default().join(" ");
        let mut at = 0;
        // Its last words come from what it reads, so there are some though none is written.
        let mut more = false;
        for wrappers in 0.. {
            let Some(word) = w.get(at) else { return };
            if wrappers > MOST_WRAPPERS {
                self.too_deep = true;
            }
            let names = names(word, part);
            let rest = join(at + 1);
            let written = part[word.end..w.last().map_or(word.end, |l| l.end)].trim_start();
            for name in &names {
                let mut said = name.clone();
                if !rest.is_empty() || more {
                    said = format!("{said} {rest}");
                }
                self.keep(said);
                if written != rest {
                    self.keep(format!("{name} {written}"));
                }
            }
            if self.too_deep {
                return;
            }
            let name = names.last().map_or("", String::as_str);
            let after = &words[at + 1..];
            match name {
                "eval" | "iex" | "invoke-expression" => self.later(rest, depth + 1),
                "trap" => {
                    self.later(after.iter().find(|a| **a != "--").map_or(String::new(), |a| a.to_string()), depth + 1)
                }
                // `watch` gives its words to a shell.
                "watch" => self.later(past_wrapper(name, &words, at).map_or(String::new(), join), depth + 1),
                "env" => {
                    if let Some(script) = split_string(after) {
                        return self.later(script, depth + 1);
                    }
                }
                "su" | "runuser" | "script" | "flock" => {
                    if let Some(script) = script_after_c(after) {
                        self.later(script, depth + 1);
                    }
                }
                "find" | "gfind" | "bfs" | "fd" | "fdfind" => {
                    let runs = |a: &str| match name {
                        "fd" | "fdfind" => matches!(a, "-x" | "-X" | "--exec" | "--exec-batch"),
                        _ => matches!(a, "-exec" | "-execdir" | "-ok" | "-okdir"),
                    };
                    for (i, _) in after.iter().enumerate().filter(|(_, a)| runs(a)) {
                        let first = at + 2 + i;
                        // It ends at `;`, or at the `+` after `{}`.
                        let end = (first..w.len())
                            .find(|&e| words[e] == ";" || (words[e] == "+" && words[e - 1] == "{}"))
                            .unwrap_or(w.len());
                        // Read as a line of its own: the words as they are written.
                        if first < end {
                            self.later(part[w[first].start..w[end - 1].end].to_string() + " {}", depth + 1);
                        }
                        if self.too_deep {
                            return;
                        }
                    }
                }
                "git" => {
                    let first = past_flags(GIT_VALUES, &words, at + 1);
                    if first > at + 1 && first < w.len() {
                        self.keep(format!("git {}", join(first)));
                    }
                }
                "cmd" | "pwsh" | "powershell" => {
                    let raw = &part[word.start..w.last().map_or(word.end, |l| l.end)];
                    self.later(shell_script(raw).unwrap_or_default(), depth + 1);
                    // Their paths are written with the character that escapes elsewhere: the last word as it stands.
                    if let Some(i) = after.iter().position(|a| !a.starts_with(['-', '/'])) {
                        let raw = &part[w[at + 1 + i].start..w[w.len() - 1].end];
                        let bare = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(raw);
                        self.later(bare.to_string(), depth + 1);
                    }
                }
                _ if SHELLS.contains(&name) => {
                    let raw = &part[word.start..w.last().map_or(word.end, |l| l.end)];
                    self.later(shell_script(raw).unwrap_or_default(), depth + 1);
                    for text in texts.iter().cloned().chain(from.map(printed).unwrap_or_default()) {
                        self.later(text, depth + 1);
                    }
                }
                _ => {}
            }
            more = more || matches!(name, "xargs" | "parallel");
            let Some(next) = past_wrapper(name, &words, at) else { return };
            at = next;
        }
    }
}

/// Git's own options that take the next word, before its subcommand.
const GIT_VALUES: &[&str] =
    &["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--exec-path", "--super-prefix", "--config-env"];

/// Whether a word before the program sets a variable: `A=1`, `A+=1`, `a[0]=1`.
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let name = name.strip_suffix('+').unwrap_or(name);
        is_name(name.split_once('[').filter(|(_, i)| i.ends_with(']')).map_or(name, |(n, _)| n))
    })
}

/// The names a program may be known by, as it is called and at last as it is looked up: without its path, a Windows
/// ending, cmd.exe's and PowerShell's escapes and `@`, in lower case.
fn names(word: &Word, part: &str) -> Vec<String> {
    let mut out = vec![word.text.clone()];
    let plain = |name: &str| {
        let n = name.replace(['^', '`'], "").trim_start_matches('@').to_lowercase();
        [".exe", ".cmd", ".bat", ".com"].iter().find_map(|e| n.strip_suffix(e)).map(str::to_string).unwrap_or(n)
    };
    for name in [base_name(&word.text).to_string(), plain(base_name(&word.text))] {
        if out.last() != Some(&name) {
            out.push(name);
        }
    }
    // A path of Windows, whose separators a shell of Unix takes for escapes: as it is written. Only one that is
    // surely such a path says what the program is (`e\nv.exe` is `env.exe` to a shell of Unix).
    let raw = part[word.start..word.end].replace(['"', '\''], "");
    let surely =
        raw.starts_with(".\\") || raw.starts_with("..\\") || raw.starts_with('%') || raw.get(1..3) == Some(":\\");
    if raw.contains('\\') && (surely || raw.to_lowercase().ends_with(".exe")) {
        let last = out.last().cloned().unwrap_or_default();
        let name = raw.rsplit(['/', '\\']).next().unwrap_or(&raw);
        out.extend([name.to_string(), plain(name)]);
        if !surely {
            out.push(last);
        }
    }
    out
}

/// What `env -S` splits into the command, with the words after it.
fn split_string(after: &[&str]) -> Option<String> {
    for (i, a) in after.iter().enumerate().take_while(|(_, a)| a.starts_with('-')) {
        let rest = |from: usize| after.get(from..).unwrap_or_default().join(" ");
        if *a == "--split-string" {
            return Some(rest(i + 1));
        }
        if let Some(script) = a.strip_prefix("--split-string=") {
            return Some(format!("{script} {}", rest(i + 1)));
        }
        if let Some((_, script)) = a.split_once('S').filter(|_| !a.starts_with("--")) {
            return Some(format!("{script} {}", rest(i + 1)));
        }
    }
    None
}

/// The script given with `-c`, as `su`, `script` and `flock` take it.
fn script_after_c(after: &[&str]) -> Option<String> {
    after.iter().enumerate().find_map(|(i, a)| {
        if let Some(script) = a.strip_prefix("--command=") {
            return Some(script.to_string());
        }
        let flag = *a == "--command" || (a.starts_with('-') && !a.starts_with("--") && a.ends_with('c'));
        flag.then(|| after.get(i + 1).map(|s| s.to_string()))?
    })
}

/// Whether a part is a shell that may read commands from what it is given.
fn reads_commands(part: &str) -> bool {
    shell_words(part).0.iter().any(|w| SHELLS.contains(&base_name(&w.text)))
}

/// The texts a part writes out, where that can be read off it: the words of `echo` and `printf`.
fn printed(part: &str) -> Vec<String> {
    let (w, _) = shell_words(part);
    let mut words = w.iter().map(|w| w.text.as_str()).skip_while(|w| assigns(w));
    if !words.next().is_some_and(|p| matches!(base_name(p), "echo" | "printf")) {
        return Vec::new();
    }
    let words: Vec<String> = words.map(|w| w.replace("\\n", "\n")).collect();
    let whole = words.join(" ");
    words.into_iter().chain([whole]).collect()
}

/// Whether the words after a command's first two decide what it runs, deletes or writes, so that "always" for those
/// two would cover far more than the person saw. Read off the command as it is, one plain part.
pub(super) fn later_words_decide(command: &str) -> bool {
    let (w, _) = shell_words(command);
    let Some(first) = w.first() else { return true };
    // A word of the shell's own, a variable set, or a program only known as the line runs, before what is asked about.
    if first.mark || assigns(&first.text) || first.text.contains('$') || SHELL_WORDS.contains(&first.text.as_str()) {
        return true;
    }
    let names = names(first, command);
    let name = names.last().map_or("", String::as_str);
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if wrapper(name).is_some() || elevator(name) || RUN_OR_WRITE.contains(&name) || RUN_OR_WRITE.contains(&bare) {
        return true;
    }
    let Some(second) = w.get(1) else { return false };
    // The two words are cut at blanks, so a quoted one may not be whole.
    second.quoted
        || (second.text.starts_with('-') && !ONLY_READ.contains(&name))
        || RUN_BY_SUBCOMMAND.iter().any(|(p, subs)| *p == name && subs.contains(&second.text.as_str()))
}

/// Programs whose later words, whatever the first is, name what they run, delete or write.
const RUN_OR_WRITE: &[&str] = &[
    // They run what they are told to.
    "find",
    "gfind",
    "bfs",
    "fd",
    "fdfind",
    "rg",
    "eval",
    "source",
    ".",
    "trap",
    "alias",
    "ssh",
    "su",
    "script",
    "iex",
    "invoke-expression",
    "start",
    "start-process",
    "forfiles",
    "cmd",
    "pwsh",
    "powershell",
    "npx",
    "bunx",
    "pnpx",
    "uvx",
    "awk",
    "gawk",
    "mawk",
    "nawk",
    "sed",
    "gsed",
    "vi",
    "vim",
    "nvim",
    "ex",
    "ed",
    "emacs",
    "gdb",
    "lldb",
    "osascript",
    // They delete.
    "rm",
    "rmdir",
    "unlink",
    "shred",
    "truncate",
    "del",
    "erase",
    "rd",
    "remove-item",
    "ri",
    "kill",
    "pkill",
    "killall",
    // They write where they are told to.
    "mv",
    "cp",
    "ln",
    "dd",
    "tee",
    "install",
    "rsync",
    "scp",
    "sftp",
    "chmod",
    "chown",
    "chgrp",
    "touch",
    "curl",
    "wget",
    "sort",
    "tar",
    "zip",
    "unzip",
    "patch",
    "move",
    "copy",
    "xcopy",
    "robocopy",
    "ren",
    "move-item",
    "copy-item",
    "set-content",
    "add-content",
    "out-file",
    "new-item",
    "invoke-webrequest",
    "iwr",
    "tree",
    "export",
];

/// Subcommands that run what the words after them say.
const RUN_BY_SUBCOMMAND: &[(&str, &[&str])] = &[
    ("git", &["submodule", "bisect", "rebase", "filter-branch", "difftool", "mergetool", "config", "grep"]),
    ("npm", &["exec", "x"]),
    ("pnpm", &["exec", "dlx"]),
    ("yarn", &["exec", "dlx"]),
    ("bun", &["x", "run"]),
    ("deno", &["eval", "run"]),
    ("go", &["run"]),
    ("uv", &["run"]),
    ("poetry", &["run"]),
    ("pipx", &["run"]),
    ("docker", &["run", "exec", "compose"]),
    ("podman", &["run", "exec", "compose"]),
    ("kubectl", &["exec", "run", "delete"]),
];

/// Programs that only read, whatever options they are given: with an option first, "always" is for it still. Any
/// other's first option says nothing of what follows (`git -C a …`, `python -m …`, `make -C a …`).
const ONLY_READ: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "grep", "egrep", "fgrep", "du", "df", "ps", "pwd", "echo", "stat", "uname",
    "which", "diff",
];

#[cfg(test)]
#[path = "reach_tests.rs"]
mod tests;
