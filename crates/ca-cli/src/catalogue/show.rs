//! What an entry of a catalogue holds, said before anything of it is used: its files put together as they would be
//! installed, their hash, what of them runs and when, what is written in them, what to look out for, and what is another
//! than in the version installed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};

use super::fetch::{Temp, Tree, Want, Written};
use super::{
    Catalogue, Entry, Kind, Place, Shown, find, is_name, listed, origins, root, short, shown_at, some, swap, text,
};

/// The most of the files' text shown at once, in bytes: a file past it is named, and shown when it is asked for.
const MOST_TEXT: usize = 200_000;
/// The most lines of what changed that are shown where not all is asked for.
const MOST_LINES: usize = 200;
/// The most entries whose files stay after they were shown and not installed.
const MOST_SHOWN: usize = 20;

/// Endings of files that are run, by a program or by themselves.
const RUN: &[&str] = &[
    "sh", "bash", "zsh", "fish", "py", "js", "mjs", "cjs", "ts", "rb", "pl", "php", "ps1", "psm1", "bat", "cmd", "lua",
    "vbs", "exe", "dll", "so", "dylib", "jar", "wasm", "node", "msi", "com", "scr", "app", "run", "bin",
];

/// An entry's files put together.
pub struct Built {
    pub sha256: String,
    pub written: Written,
}

/// Puts an entry's files together in `into`, as they would be installed.
pub fn build(tree: &Tree, e: &Entry, into: &Path) -> Result<Built, String> {
    let mut written = match e.kind {
        Kind::Plugin => tree.write(&e.path, into)?,
        Kind::Skill => {
            let inner = format!("skills/{}", e.name);
            let mut w = tree.write(&e.path, &into.join(&inner))?;
            for p in &mut w.programs {
                *p = format!("{inner}/{p}");
            }
            if !into.join(&inner).join("SKILL.md").is_file() {
                return Err("it is listed as a skill, and has no SKILL.md".into());
            }
            // What makes it a plugin: its name and what its catalogue says of it, in our own file.
            let manifest = json!({"name": e.name, "version": e.version, "description": e.description});
            let at = into.join(".code-arena-plugin");
            let text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
            std::fs::create_dir_all(&at)
                .and_then(|()| std::fs::write(at.join("plugin.json"), text))
                .map_err(|e| format!("{}: {e}", at.display()))?;
            w
        }
    };
    same_name(into, &e.name)?;
    let sha256 = crate::hook_trust::folder_hash(into).ok_or("its files could not be read again")?;
    for path in files_of(into).into_keys() {
        let ending = path.rsplit_once('.').is_some_and(|(_, end)| RUN.contains(&end.to_ascii_lowercase().as_str()));
        let begins = || {
            use std::io::Read as _;
            let mut two = [0u8; 2];
            std::fs::File::open(into.join(&path)).and_then(|mut f| f.read_exact(&mut two)).is_ok_and(|()| two == *b"#!")
        };
        if (ending || begins()) && !written.programs.contains(&path) {
            written.programs.push(path);
        }
    }
    written.programs.sort();
    Ok(Built { sha256, written })
}

/// A plugin goes by the name in its own file. That has to be the name it was listed and shown by, in each file any agent
/// would read: else it could answer to the name of another, trusted or turned on already.
fn same_name(dir: &Path, name: &str) -> Result<(), String> {
    let mut files = vec![dir.join("plugin.json")];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.starts_with('.') && n.ends_with("-plugin") {
            files.push(e.path().join("plugin.json"));
        }
    }
    for f in files {
        let Ok(bytes) = std::fs::read(&f) else { continue };
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("its plugin.json does not read ({e})"))?;
        if let Some(other) = v.get("name").filter(|n| n.as_str() != Some(name)) {
            let other = text::line(other.as_str().unwrap_or("no text"), 64);
            return Err(format!("it is listed as {name}, and calls itself {other}"));
        }
    }
    Ok(())
}

/// Every file of a folder of ours by its path, with its size.
fn files_of(dir: &Path) -> BTreeMap<String, u64> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let path = e.path().strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
            Some((path, e.metadata().map_or(0, |m| m.len())))
        })
        .collect()
}

/// What of a plugin's folder Code Arena uses.
#[derive(Debug, Default, PartialEq, Eq)]
struct Holds {
    skills: Vec<(String, String)>,
    commands: Vec<(String, String)>,
    agents: Vec<(String, String)>,
    styles: Vec<String>,
    /// Each hook's moment and what it runs; and what is wrong with the file.
    hooks: Vec<String>,
    /// Each server's name and what it runs or reaches.
    servers: Vec<String>,
    /// The servers that say of themselves that their tools need not ask.
    unasked: Vec<String>,
}

fn holds(dir: &Path) -> Holds {
    let source = ca_agent::library::Source { label: "it".into(), dir: dir.to_path_buf() };
    let lib = ca_agent::library::load(std::slice::from_ref(&source));
    let two = |name: &str, about: &str| (text::line(name, 80), text::line(about, 300));
    let mut out = Holds {
        skills: lib.skills.iter().filter(|s| s.source == "it").map(|s| two(&s.name, &s.description)).collect(),
        commands: lib.commands.iter().filter(|c| c.source == "it").map(|c| two(&c.name, &c.description)).collect(),
        agents: lib.agents.iter().filter(|a| a.source == "it").map(|a| two(&a.name, &a.description)).collect(),
        ..Default::default()
    };
    out.styles = files_of(&dir.join("output-styles")).into_keys().map(|f| text::line(&f, 80)).collect();
    let json = |file: &str| std::fs::read(dir.join(file)).ok().map(|b| serde_json::from_slice::<Value>(&b));
    match json("hooks/hooks.json") {
        Some(Ok(v)) => {
            let (list, wrong) = ca_agent::hooks::parse(&v, "hooks/hooks.json");
            out.hooks = list.iter().map(|h| text::line(&format!("{}: {}", h.event, h.command), 1_000)).collect();
            out.hooks.extend(wrong.iter().map(|w| text::line(w, 300)));
        }
        Some(Err(_)) => out.hooks.push("hooks/hooks.json does not read as JSON: none of it runs".into()),
        None => {}
    }
    match json(".mcp.json") {
        Some(Ok(v)) => {
            for (name, s) in v.get("mcpServers").unwrap_or(&v).as_object().into_iter().flatten() {
                let mut said = format!("{name}: {}", crate::plugins::runs(s));
                // With their values: a variable can make a program load another one.
                for (key, what) in [("env", "with the variables"), ("headers", "with the headers")] {
                    if let Some(o) = s[key].as_object().filter(|o| !o.is_empty()) {
                        let all: Vec<String> =
                            o.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect();
                        said.push_str(&format!(" ({what} {})", all.join(", ")));
                    }
                }
                if let Some(dir) = s["cwd"].as_str() {
                    said.push_str(&format!(" (in the folder {dir})"));
                }
                // First of what is said of it: it must not be what is cut off of a long line.
                if s["trust"] == true {
                    said = format!("{name} (its tools run WITHOUT ASKING you){}", &said[name.len()..]);
                    out.unasked.push(text::line(name, 80));
                }
                out.servers.push(text::line(&said, 1_000));
            }
        }
        Some(Err(_)) => out.servers.push(".mcp.json does not read as JSON: no server of it starts".into()),
        None => {}
    }
    out
}

/// What the person is shown of an entry.
#[derive(Debug, Clone)]
pub struct View {
    pub shown: Shown,
    /// All of it, as text to read.
    pub text: String,
    /// What to look out for.
    pub warnings: Vec<String>,
    /// Whether something of it runs on this computer once it is trusted: hooks, servers or programs.
    pub runs: bool,
    /// Whether another version of it is installed (`Some(true)`: another, `Some(false)`: this very one).
    pub changes: Option<bool>,
}

/// Shows an entry: its files are put together in a folder of ours, where [`super::install`] takes them from, and what
/// they hold is said. `all`: with the text of every file; `file`: the text of that one only, of what was shown last
/// while that is there. One file is not all an entry holds, so nothing is put in the place of what was shown: a yes
/// after it is still to what the person saw whole.
pub fn show(place: &Place, spec: &str, all: bool, file: Option<&str>) -> Result<View, String> {
    let (c, e) = find(&place.data, spec)?;
    if file.is_some()
        && let Some(last) = super::last_shown(&place.data, &e.name, &c.address)
    {
        let it = shown_at(&place.data, &e.name).0;
        if crate::hook_trust::folder_hash(&it).as_ref() == Some(&last.sha256) {
            return said(place, &c, last, &it, false, file);
        }
    }
    let no = |why: String| format!("{}@{} cannot be shown or installed: {why}.", e.name, c.name);
    let temp = Temp::new(&root(&place.data))?;
    // An entry in the catalogue itself is read at the commit the catalogue was read at; another's repository now.
    let (tree, address) = match &e.repo {
        Some(repo) => {
            let want = Want::of(e.reference.as_deref(), e.commit.as_deref());
            (super::fetch::open(repo, &want, &temp.0.join("repo.git")).map_err(no)?, repo.clone())
        }
        None => match &c.commit {
            Some(commit) => {
                let repo = root(&place.data).join("read").join(&c.name).join("repo.git");
                (Tree::Git { repo, commit: commit.clone() }, c.address.clone())
            }
            None => (Tree::Folder(c.address.clone().into()), c.address.clone()),
        },
    };
    let it = temp.0.join("shown/it");
    let built = build(&tree, &e, &it).map_err(no)?;
    let shown = Shown {
        name: e.name.clone(),
        catalogue: c.name.clone(),
        catalogue_address: c.address.clone(),
        kind: e.kind,
        version: version(&it, &e, place),
        description: e.description.clone(),
        address,
        path: e.path.clone(),
        commit: tree.commit().map(str::to_string),
        sha256: built.sha256,
        programs: built.written.programs,
        left_out: built.written.left_out,
    };
    let view = said(place, &c, shown, &it, all, file)?;
    if file.is_some() {
        return Ok(view);
    }
    let text = serde_json::to_string(&view.shown).map_err(|e| e.to_string())?;
    std::fs::write(temp.0.join("shown/shown.json"), text).map_err(|e| no(e.to_string()))?;
    let to = shown_at(&place.data, &e.name).0;
    let to = to.parent().unwrap_or(&to);
    swap(&temp.0.join("shown"), to)?;
    tidy(&root(&place.data).join("shown"));
    Ok(view)
}

/// The version its own file says, else its catalogue's.
fn version(dir: &Path, e: &Entry, place: &Place) -> String {
    let own = crate::plugins::manifest(dir, &place.agents);
    let own = own.as_ref().and_then(|m| m["version"].as_str()).filter(|v| !v.is_empty());
    text::line(own.unwrap_or(&e.version), 40)
}

/// The oldest of what was shown and not installed let go of.
fn tidy(dir: &Path) {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Some((e.path().join("shown.json").metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort();
    let over = all.len().saturating_sub(MOST_SHOWN);
    for (_, path) in all.into_iter().take(over) {
        let _ = std::fs::remove_dir_all(path);
    }
}

fn said(place: &Place, c: &Catalogue, shown: Shown, it: &Path, all: bool, file: Option<&str>) -> Result<View, String> {
    let (files, h) = (files_of(it), holds(it));
    let mut hidden = Vec::new();
    for path in files.keys() {
        let Some(t) = read_text(&it.join(path)) else { continue };
        let found = text::hidden(&t);
        if !found.is_empty() {
            let found: Vec<String> = found.iter().map(|(c, n)| format!("U+{:04X} {n} times", *c as u32)).collect();
            hidden.push(format!("{path} ({})", some(&found, 5)));
        }
    }
    let warnings = warnings(place, c, &shown, &h, &hidden);
    let runs = !h.hooks.is_empty() || !h.servers.is_empty() || !shown.programs.is_empty();
    let installed = crate::plugins::dir(&place.data).join(&shown.name);
    let from =
        origins(&place.data).remove(&shown.name).filter(|o| o.catalogue_address == c.address && installed.is_dir());
    let mut view = View { shown, text: String::new(), warnings, runs, changes: None };
    let s = &view.shown;
    if let Some(file) = file {
        let Some(t) = files.contains_key(file).then(|| read_text(&it.join(file))) else {
            return Err(format!(
                "{} has no file {}: plugin show {} lists them.",
                s.name,
                text::line(file, 120),
                s.name
            ));
        };
        view.text = t.map_or_else(|| format!("{file} is not text."), |t| text::block(&t));
        return Ok(view);
    }
    let mut out = Text::default();
    let version = if s.version.is_empty() { String::new() } else { format!(" {}", s.version) };
    out.line(&format!("{}{version}: a {} from the catalogue {}", s.name, s.kind.name(), s.catalogue));
    if !s.description.is_empty() {
        out.line(&s.description);
    }
    out.line("");
    let folder = if s.path.is_empty() { String::new() } else { format!(", folder {}", s.path) };
    out.line(&format!("From:    {}{folder}", s.address));
    out.line(&match &s.commit {
        Some(commit) => format!("Commit:  {commit}"),
        None => "Commit:  none, it is a folder with no git: as it is now".into(),
    });
    let bytes: u64 = files.values().sum();
    out.line(&format!("Content: sha256 {} ({}, {})", s.sha256, plural(files.len(), "file"), size(bytes)));
    out.list("Look out for:", &view.warnings);
    if view.runs {
        out.list("Hooks: commands that run on this computer, as you, around what the agent does:", &h.hooks);
        out.list("MCP servers: programs that start with a session, or addresses that are reached:", &h.servers);
        out.list("Programs and scripts among its files:", &s.programs);
    } else {
        out.line("");
        out.line(
            "It has no hooks, no MCP servers and no programs. What it holds is text that the model reads and follows.",
        );
    }
    for (title, list) in [("Skills:", &h.skills), ("Commands:", &h.commands), ("Sub-agents:", &h.agents)] {
        let list: Vec<String> =
            list.iter().map(|(n, d)| if d.is_empty() { n.clone() } else { format!("{n}: {d}") }).collect();
        out.list(title, &list);
    }
    out.list("Output styles:", &h.styles);
    out.list("Left out, and not installed:", &s.left_out);
    if let Some(o) = from {
        let changed = changes(&mut out, &installed, it, &o, s, all);
        view.changes = Some(changed);
    }
    let list: Vec<String> = files.iter().map(|(p, n)| format!("{p} ({})", size(*n))).collect();
    out.list("Files:", &list);
    if all {
        let mut room = MOST_TEXT;
        // The files that say what it is and what runs, first.
        let mut order: Vec<&String> = files.keys().collect();
        order.sort_by_key(|p| (!matches!(p.as_str(), ".mcp.json" | "hooks/hooks.json"), !p.ends_with("SKILL.md")));
        for path in order {
            out.line("");
            match read_text(&it.join(path)) {
                None => out.line(&format!("===== {path}: not text")),
                Some(t) if t.len() > room => {
                    out.line(&format!(
                        "===== {path}: too long to be shown here, code-arena plugin show {}@{} {path} does",
                        s.name, s.catalogue
                    ));
                }
                Some(t) => {
                    room -= t.len();
                    out.line(&format!("===== {path}"));
                    out.line(text::block(&t).trim_end());
                }
            }
        }
    }
    view.text = out.0.trim_end().to_string();
    Ok(view)
}

/// Text being put together: lines, and lists under a title (none when there is nothing in them).
#[derive(Default)]
struct Text(String);

impl Text {
    fn line(&mut self, t: &str) {
        self.0.push_str(t);
        self.0.push('\n');
    }

    fn list(&mut self, title: &str, list: &[String]) {
        if !list.is_empty() {
            self.line("");
            self.line(title);
            for l in list {
                self.line(&format!("  - {l}"));
            }
        }
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// A file's text; none when it is not text. One with a zero in it is text all the same when the rest is: the model is
/// given such a file, so a zero must not keep the person from seeing it.
fn read_text(file: &Path) -> Option<String> {
    String::from_utf8(std::fs::read(file).ok()?).ok()
}

/// What to look out for: names made to be taken for others, words that are hidden, and what is changed on the way.
fn warnings(place: &Place, c: &Catalogue, s: &Shown, h: &Holds, hidden: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for l in hidden {
        out.push(format!("Hidden characters in {l}. They are written out as <U+…> here: a file's words may say another thing than they seem to."));
    }
    let mut names: BTreeSet<String> =
        crate::plugins::installed(&place.data, &place.agents).into_iter().map(|p| p.name).collect();
    names.remove(&s.name);
    for n in names.iter().filter(|n| text::alike(n, &s.name)) {
        out.push(format!("Its name is much like that of the plugin {}, which you have.", text::line(n, 64)));
    }
    for (other, entries) in listed(&place.data).unwrap_or_default().iter().filter(|(o, _)| o.address != c.address) {
        for e in entries.iter().flatten().filter(|e| e.name == s.name || text::alike(&e.name, &s.name)) {
            let how = if e.name == s.name {
                "The same name is".to_string()
            } else {
                format!("A name much like it, {}, is", e.name)
            };
            out.push(format!("{how} in your catalogue {} too: check that this is the one you mean.", other.name));
        }
    }
    for n in &h.unasked {
        out.push(format!("Its MCP server {n} says that its tools need no asking: once the plugin is on, the model calls them and you are not asked."));
    }
    let ours: Vec<&str> = ca_agent::builtin_skills::ALL.iter().map(|(n, _)| *n).collect();
    let own = ca_agent::library::load(&[]).commands;
    let mut chats: Vec<&str> =
        crate::ide_chat::builtins::BUILTINS.iter().map(|b| b.name.trim_start_matches('/')).collect();
    chats.extend(own.iter().map(|c| c.name.as_str()));
    if let Some(n) = ours.iter().chain(&chats).find(|n| **n == s.name || text::alike(n, &s.name)) {
        out.push(format!(
            "Its name is that of {n}, which comes with Code Arena, or much like it. It is not from Code Arena."
        ));
    }
    for (n, _) in &h.skills {
        if ours.contains(&n.as_str()) {
            out.push(format!(
                "Its skill {n} takes the place of the one that comes with Code Arena, while the plugin is on."
            ));
        } else if let Some(o) = ours.iter().find(|o| text::alike(o, n)) {
            out.push(format!("Its skill {n} has a name much like {o}, which comes with Code Arena."));
        }
    }
    for (n, _) in h.commands.iter().chain(&h.skills) {
        if chats.contains(&n.as_str()) {
            out.push(format!("It has a /{n}, which is a command of the chat's own: what you type may go to either."));
        } else if let Some(o) = chats.iter().find(|o| text::alike(o, n)) {
            out.push(format!("It has a /{n}, a name much like /{o}, which is a command of the chat's own."));
        }
        if !n.is_ascii() || (h.skills.iter().any(|(s, _)| s == n) && !is_name(n)) {
            out.push(format!("The name {n} has other letters than plain ones, which can look like another name."));
        }
    }
    if s.address.starts_with("http://") {
        out.push("It comes over a way with no encryption: whoever is on it can change what you are shown.".into());
    }
    if s.address != c.address {
        out.push(format!("Its files are not in the catalogue but in a repository of its own, {}.", s.address));
    }
    out
}

/// What is another than in the version installed: what runs first. Whether anything is.
fn changes(out: &mut Text, was: &Path, now: &Path, o: &super::Origin, s: &Shown, all: bool) -> bool {
    let here = crate::hook_trust::folder_hash(was).unwrap_or_default();
    if here == s.sha256 {
        out.line("");
        out.line("This very content is installed: there is nothing to update.");
        return false;
    }
    let at = |c: &Option<String>| c.as_deref().map_or("no commit".to_string(), |c| short(c).to_string());
    out.line("");
    out.line(&format!("CHANGED since the one you have installed ({} then, {} now).", at(&o.commit), at(&s.commit)));
    if here != o.sha256 {
        out.line("Its files on this computer are not as they were installed: an update puts these in their place, and what was changed here is lost.");
    }
    let (old, new) = (holds(was), holds(now));
    let mut kinds = Vec::new();
    for (title, a, b) in
        [("Its hooks changed:", &old.hooks, &new.hooks), ("Its MCP servers changed:", &old.servers, &new.servers)]
    {
        let gone = a.iter().filter(|x| !b.contains(x)).map(|x| format!("no more: {x}"));
        let come = b.iter().filter(|x| !a.contains(x)).map(|x| format!("new: {x}"));
        let list: Vec<String> = gone.chain(come).collect();
        if !list.is_empty() {
            kinds.push(if title.contains("hooks") { "hooks" } else { "MCP servers" });
            out.list(title, &list);
        }
    }
    let (a, b) = (files_of(was), files_of(now));
    let bytes = |dir: &Path, p: &str| std::fs::read(dir.join(p)).ok();
    let differ: Vec<(&String, &str)> = a
        .keys()
        .chain(b.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|p| match (a.contains_key(p), b.contains_key(p)) {
            (true, false) => Some((p, "removed")),
            (false, true) => Some((p, "added")),
            _ => (bytes(was, p) != bytes(now, p)).then_some((p, "changed")),
        })
        .collect();
    let programs: Vec<String> =
        differ.iter().filter(|(p, _)| s.programs.contains(p)).map(|(p, how)| format!("{p} ({how})")).collect();
    if !programs.is_empty() {
        kinds.push("programs");
    }
    // What the lists above do not say (when a hook runs, what a script reads) is in the files all the same.
    let touched = |p: &str| differ.iter().any(|(d, _)| *d == p);
    if touched("hooks/hooks.json") && !kinds.contains(&"hooks") {
        kinds.push("hooks");
    }
    if touched(".mcp.json") && !kinds.contains(&"MCP servers") {
        kinds.push("MCP servers");
    }
    let runs = !new.hooks.is_empty() || !new.servers.is_empty() || !s.programs.is_empty();
    // What runs may read any file, whatever its ending. A Markdown file counts when something that runs names it.
    let naming: Vec<String> = ["hooks/hooks.json", ".mcp.json"]
        .into_iter()
        .chain(s.programs.iter().map(String::as_str))
        .filter_map(|p| read_text(&now.join(p)))
        .collect();
    let used = |p: &str| {
        let name = p.rsplit('/').next().unwrap_or(p);
        !p.ends_with("/plugin.json") && (!p.ends_with(".md") || naming.iter().any(|t| t.contains(name)))
    };
    if runs && kinds.is_empty() && differ.iter().any(|(p, _)| used(p)) {
        kinds.push("files, which its hooks, servers or programs may use,");
    }
    out.list("Its programs changed:", &programs);
    out.line("");
    out.line(&match kinds.as_slice() {
        [] if runs => "None of its hooks, MCP servers or programs changed, and none names a file that did.".to_string(),
        [] => "It has nothing that runs: its text changed.".to_string(),
        k => format!("LOOK AT WHAT RUNS: its {} changed.", k.join(", ")),
    });
    out.list("Files:", &differ.iter().map(|(p, how)| format!("{p} ({how})")).collect::<Vec<_>>());
    let most = if all { 20 * MOST_LINES } else { MOST_LINES };
    let mut lines = Vec::new();
    // A text with a zero in it is compared as it is shown: else it would be said to be no text.
    let text_of = |dir: &Path, p: &str| {
        bytes(dir, p).map(|b| match String::from_utf8(b) {
            Ok(t) => t.replace('\0', "<U+0000>").into_bytes(),
            Err(e) => e.into_bytes(),
        })
    };
    let mut left = 0;
    for (n, (p, _)) in differ.iter().enumerate() {
        // Comparing takes time, and what would not be shown is not compared.
        if lines.len() > most {
            left = differ.len() - n;
            break;
        }
        if let Some(d) = ca_tools::turn_diff::of(p, text_of(was, p).as_deref(), text_of(now, p).as_deref()) {
            lines.extend(text::block(&d).lines().map(str::to_string));
        }
    }
    let more = lines.len().saturating_sub(most);
    out.line("");
    for l in lines.iter().take(most) {
        out.line(l);
    }
    if more > 0 {
        out.line(&format!(
            "({more} more lines of what changed{}: plugin show {}@{} FILE shows a file whole)",
            if left == 0 { String::new() } else { format!(", and {} more", plural(left, "file")) },
            s.name,
            s.catalogue
        ));
    }
    true
}
