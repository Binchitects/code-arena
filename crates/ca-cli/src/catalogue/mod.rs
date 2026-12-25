//! Catalogues of plugins and skills: lists that other people keep in a git repository or a folder. The person adds one
//! by its address, searches it, reads what an entry holds, and installs that.
//!
//! What is kept, in `catalogues/` of the data folder (nothing is there, and nothing is fetched, until they add one):
//!
//! - `catalogues.json`: the catalogues added, each with its address and the commit it was read at, and for each plugin
//!   installed from one, where it is from ([`Origin`]);
//! - `read/NAME/`: a catalogue as last read: `index.json`, and `repo.git` when it is a git repository;
//! - `shown/NAME/`: the entry last shown under that name, its files as they would be installed, and `NAME.json`.
//!
//! From the list to a plugin that runs there are three steps, each the person's own:
//!
//! 1. [`show`] writes the entry's files into `shown/` and says all it holds, with the SHA-256 of the whole. Nothing of
//!    it is used or run.
//! 2. [`install`] takes that very folder, when its hash is still the one that was shown, and puts it among the plugins.
//!    An entry not shown, or shown with another hash, is not installed. A plugin installed is off.
//! 3. Enabling it (`plugins::turned`) trusts it by the same hash. When its folder is another than that, nothing of it is
//!    used: not its hooks and servers, as for every plugin, and not its text either ([`held`]).
//!
//! An update is the first two steps again, with what changed said. For a plugin that is on, the yes to what was shown is
//! also the trust in it: the files and the trust change together, since a session that runs reads the plugin's folder
//! too, and must at no time find something there that the person did not say yes to.
//!
//! A skill is installed as a plugin that holds just that skill, so that there is one list, one trust and one way to
//! remove what came from elsewhere.

pub mod command;
pub(crate) mod fetch;
mod index;
mod show;
#[cfg(test)]
mod tests;
mod text;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ca_core::compat::Agents;
use serde::{Deserialize, Serialize};
use serde_json::json;

use fetch::{Temp, Tree, Want};
pub use index::{Entry, Kind};
use index::{Index, is_name};
pub use show::{View, show};

/// The most catalogues kept.
const MOST: usize = 50;

/// Where this runs, and for whom.
#[derive(Debug, Clone)]
pub struct Place {
    pub data: PathBuf,
    pub home: Option<PathBuf>,
    pub cwd: PathBuf,
    /// The agents the person names: plugins are read with them.
    pub agents: Agents,
}

/// A catalogue the person added.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalogue {
    pub name: String,
    pub address: String,
    /// The branch or tag it is read at, when they gave one.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// When it was last read, in seconds of Unix time.
    #[serde(default)]
    pub read: u64,
}

/// Where an installed plugin is from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub catalogue: String,
    /// The catalogue's address: another catalogue given the same name later is not where it is from.
    pub catalogue_address: String,
    /// The repository or folder its files are from, the folder in it, and the commit.
    pub address: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The hash of its folder as it was installed.
    pub sha256: String,
    /// Set when the catalogue has another one, as it was last read: what is said of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    catalogues: Vec<Catalogue>,
    #[serde(default)]
    installed: BTreeMap<String, Origin>,
}

fn root(data: &Path) -> PathBuf {
    data.join("catalogues")
}

fn state(data: &Path) -> Result<State, String> {
    let file = root(data).join("catalogues.json");
    match std::fs::read_to_string(&file) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{} does not read: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// The state changed, with no other Code Arena changing it meanwhile. Nothing slow is done in here.
fn change<T>(data: &Path, f: impl FnOnce(&mut State) -> Result<T, String>) -> Result<T, String> {
    let root = root(data);
    let said = |e: std::io::Error| format!("{}: {e}", root.display());
    std::fs::create_dir_all(&root).map_err(said)?;
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("lock"))
        .and_then(|f| f.lock().map(|()| f))
        .map_err(said)?;
    let mut now = state(data)?;
    let done = f(&mut now)?;
    save(data, &now)?;
    drop(lock);
    Ok(done)
}

fn save(data: &Path, now: &State) -> Result<(), String> {
    let file = root(data).join("catalogues.json");
    let text = serde_json::to_string_pretty(now).map_err(|e| e.to_string())?;
    ca_core::durable::write_private(&file, text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))
}

/// The catalogues added.
pub fn all(data: &Path) -> Result<Vec<Catalogue>, String> {
    Ok(state(data)?.catalogues)
}

/// Where the plugins installed from catalogues are from, by their names.
pub fn origins(data: &Path) -> BTreeMap<String, Origin> {
    state(data).map(|s| s.installed).unwrap_or_default()
}

/// A plugin removed, or installed from elsewhere: it is no longer a catalogue's.
pub fn forget(data: &Path, name: &str) {
    if origins(data).contains_key(name) {
        let _ = change(data, |s| Ok(s.installed.remove(name)));
    }
}

/// Whether nothing of a plugin is used now: it is from a catalogue, and is not what the person trusted. The text of such
/// a plugin (its skills, commands and sub-agents) was written by strangers too, and tells the model what to do.
pub fn held(data: &Path, p: &crate::plugins::Plugin) -> bool {
    // When it cannot be read which ones are from a catalogue, any that is not trusted may be.
    let from = state(data).map_or(true, |s| s.installed.contains_key(&p.name));
    from && crate::plugins::trust_of(data, p) != crate::plugins::Trust::Trusted
}

/// What is said of a plugin that is held and has no hooks or servers, whose own notes would say it.
pub fn text_held_said(data: &Path, p: &crate::plugins::Plugin) -> Option<String> {
    let speaks = p.root.join("hooks/hooks.json").is_file() || p.root.join(".mcp.json").is_file();
    if speaks || !held(data, p) { None } else { crate::plugins::untrusted_said(data, p) }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The start of a commit, as it is said.
pub fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

/// An address the person typed: a git repository's, or a folder's whole path.
fn typed(place: &Place, address: &str) -> Result<String, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Say where the catalogue is: a git address (https://…, git@…) or a folder.".into());
    }
    let folder = match (address.strip_prefix("~/"), &place.home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => place.cwd.join(address),
    };
    // What git would read as an address is one, whatever folder may be here under that name.
    if fetch::is_remote(address) || address.contains("::") {
        return fetch::git_address(address).map_err(|e| format!("Not added: {e}."));
    }
    let folder = folder.canonicalize().map_err(|e| format!("{}: {e}", folder.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }
    let whole = folder.to_string_lossy().into_owned();
    // Windows writes a whole path in a way that git does not read.
    Ok(match whole.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => whole,
    })
}

/// A catalogue read into a folder of ours: its index, and the tree its entries are in.
fn read(address: &str, reference: Option<&str>, into: &Path, agents: &Agents) -> Result<(Tree, Index), String> {
    let tree = fetch::open(address, &Want::of(reference, None), &into.join("repo.git"))?;
    let mut files = vec![".code-arena-plugin/catalogue.json".to_string(), "catalogue.json".to_string()];
    files.extend(agents.plugin_folders().into_iter().map(|f| format!("{f}/marketplace.json")));
    let index = match tree.read(&files, index::MOST_BYTES)?.into_iter().flatten().next() {
        Some(bytes) => index::parse(&bytes)?,
        None => found(&tree, agents)?,
    };
    if index.entries.is_empty() && index.left_out.is_empty() {
        return Err("it lists nothing: a catalogue has a catalogue.json, or folders in plugins/ or skills/".into());
    }
    let text = serde_json::to_string(&index).map_err(|e| e.to_string())?;
    std::fs::write(into.join("index.json"), text).map_err(|e| format!("its index could not be kept: {e}"))?;
    Ok((tree, index))
}

/// What a catalogue with no index holds: each folder of its `plugins/` and `skills/`, described by its own file.
fn found(tree: &Tree, agents: &Agents) -> Result<Index, String> {
    let mut index = Index::default();
    let manifests: Vec<String> = std::iter::once(".code-arena-plugin".to_string())
        .chain(agents.plugin_folders())
        .map(|f| format!("{f}/plugin.json"))
        .chain(["plugin.json".to_string()])
        .collect();
    for (dir, kind) in [("plugins", Kind::Plugin), ("skills", Kind::Skill)] {
        let files = if kind == Kind::Skill { vec!["SKILL.md".to_string()] } else { manifests.clone() };
        let mut names = tree.folders(dir);
        names.truncate(index::MOST_ENTRIES + 1);
        let asked: Vec<String> =
            names.iter().flat_map(|n| files.iter().map(move |f| format!("{dir}/{n}/{f}"))).collect();
        // A folder with a line's end in its name would be read as two by git.
        if asked.iter().any(|p| p.contains('\n')) {
            return Err(format!("a folder of its {dir}/ has a line's end in its name"));
        }
        let read = tree.read(&asked, 1024 * 1024)?;
        for (name, about) in names.iter().zip(read.chunks(files.len())) {
            if !is_name(name) {
                index.leave(format!("{}: not a name (letters, digits, - and _, at most 64)", text::line(name, 64)));
                continue;
            }
            let about = about.iter().flatten().next();
            let (description, version) = match (kind, about) {
                (Kind::Skill, None) => {
                    index.leave(format!("{name}: it has no SKILL.md"));
                    continue;
                }
                (_, None) => (String::new(), String::new()),
                (Kind::Skill, Some(b)) => {
                    let head = ca_agent::library::front_matter(&String::from_utf8_lossy(b)).0;
                    (head.get("description").cloned().unwrap_or_default(), String::new())
                }
                (Kind::Plugin, Some(b)) => {
                    let v: serde_json::Value = serde_json::from_slice(b).unwrap_or_default();
                    let word = |k: &str| v[k].as_str().unwrap_or("").to_string();
                    (word("description"), word("version"))
                }
            };
            index.put(Entry {
                name: name.clone(),
                kind,
                description: text::line(&description, 500),
                version: text::line(&version, 40),
                path: format!("{dir}/{name}"),
                repo: None,
                reference: None,
                commit: None,
            });
        }
    }
    Ok(index)
}

/// Puts a folder in the place of another, the old one back when that does not work.
fn swap(new: &Path, to: &Path) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", to.display());
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(said)?;
    }
    let old = Temp::new(to.parent().unwrap_or(to))?;
    let aside = old.0.join("old");
    let had = std::fs::symlink_metadata(to).is_ok();
    if had {
        std::fs::rename(to, &aside).map_err(said)?;
    }
    std::fs::rename(new, to).map_err(|e| {
        if had {
            let _ = std::fs::rename(&aside, to);
        }
        said(e)
    })
}

/// Adds a catalogue: read once, and nothing of it used. What is said of it.
pub fn add(place: &Place, address: &str, name: Option<&str>, reference: Option<&str>) -> Result<String, String> {
    let address = typed(place, address)?;
    if let Some(r) = reference.filter(|r| !fetch::is_reference(r)) {
        return Err(format!("{} is not a branch's or a tag's name.", text::line(r, 80)));
    }
    let free = |all: &[Catalogue], name: Option<&str>| {
        if let Some(c) = all.iter().find(|c| c.address == address) {
            return Err(format!(
                "That catalogue is here already, as {}: plugin catalogue refresh reads it again.",
                c.name
            ));
        }
        if let Some(c) = name.and_then(|n| all.iter().find(|c| c.name.eq_ignore_ascii_case(n))) {
            return Err(format!(
                "There is a catalogue {} already ({}): give this one a name with --name.",
                c.name, c.address
            ));
        }
        if all.len() >= MOST {
            return Err(format!("At most {MOST} catalogues are kept: remove one first."));
        }
        Ok(())
    };
    if let Some(n) = name.filter(|n| !is_name(n)) {
        return Err(format!("{} is not a name: letters, digits, - and _.", text::line(n, 64)));
    }
    free(&all(&place.data)?, name)?;
    let temp = Temp::new(&root(&place.data))?;
    let (tree, index) = read(&address, reference, &temp.0, &place.agents)
        .map_err(|e| format!("The catalogue {address} was not added: {e}."))?;
    // Its own name for itself, else its address's last part: only ever a name to call it by, never where it is from.
    let last = address.trim_end_matches('/').rsplit(['/', '\\', ':']).next().unwrap_or("");
    let last: String =
        last.trim_end_matches(".git").chars().map(|c| if c == '.' || c == ' ' { '-' } else { c }).collect();
    let name = name.map(str::to_string).or(Some(index.name.clone()).filter(|n| is_name(n))).unwrap_or(last);
    if !is_name(&name) {
        return Err("It has no name that can be used here: give it one with --name.".into());
    }
    let commit = tree.commit().map(str::to_string);
    let others = change(&place.data, |s| {
        free(&s.catalogues, Some(&name))?;
        swap(&temp.0, &root(&place.data).join("read").join(&name))?;
        s.catalogues.push(Catalogue {
            name: name.clone(),
            address: address.clone(),
            reference: reference.map(str::to_string),
            commit: commit.clone(),
            read: now(),
        });
        s.catalogues.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(s.catalogues.iter().map(|c| c.name.clone()).filter(|n| text::alike(n, &name)).collect::<Vec<_>>())
    })?;
    let at = commit.map(|c| format!(" at commit {}", short(&c))).unwrap_or_default();
    let mut said = format!("Added the catalogue {name}: {} from {address}{at}. ", count(index.entries.len()));
    said.push_str(
        "Nothing of it is installed or run: plugin search WORDS finds in it, plugin show NAME says what one holds.",
    );
    for o in others {
        said.push_str(&format!(
            "\nIts name is much like that of your catalogue {o}: check that the address is the one you mean."
        ));
    }
    if address.starts_with("http://") {
        said.push_str("\nIt is reached without encryption: whoever is on the way can change what you are shown.");
    }
    if let Some(i) = Some(&index.left_out).filter(|l| !l.is_empty()) {
        said.push_str(&format!("\nLeft out: {}.", some(i, 5)));
    }
    Ok(said)
}

fn count(n: usize) -> String {
    if n == 1 { "1 entry".into() } else { format!("{n} entries") }
}

/// The first few of a list, and how many more there are.
fn some(list: &[String], most: usize) -> String {
    let more = list.len().saturating_sub(most);
    let mut out = list.iter().take(most).cloned().collect::<Vec<_>>().join("; ");
    if more > 0 {
        out.push_str(&format!("; and {more} more"));
    }
    out
}

/// Removes a catalogue. What was installed from it stays.
pub fn remove(data: &Path, name: &str) -> Result<String, String> {
    let from = change(data, |s| {
        let Some(at) = s.catalogues.iter().position(|c| c.name == name) else { return Err(none_named(name, s)) };
        let gone = s.catalogues.remove(at);
        let from: Vec<String> =
            s.installed.iter().filter(|(_, o)| o.catalogue_address == gone.address).map(|(n, _)| n.clone()).collect();
        let _ = std::fs::remove_dir_all(root(data).join("read").join(&gone.name));
        Ok(from)
    })?;
    let mut said = format!("Removed the catalogue {name}.");
    if !from.is_empty() {
        said.push_str(&format!(" What you installed from it stays, with no more updates: {}.", from.join(", ")));
    }
    Ok(said)
}

fn none_named(name: &str, s: &State) -> String {
    let have: Vec<&str> = s.catalogues.iter().map(|c| c.name.as_str()).collect();
    let have = if have.is_empty() { "none is added".to_string() } else { format!("there is {}", have.join(", ")) };
    format!("There is no catalogue {}: {have}.", text::line(name, 64))
}

/// Reads catalogues again (one, or all), and looks whether what was installed from them is another there now. Nothing
/// installed is changed. A line for each.
pub fn refresh(place: &Place, name: Option<&str>) -> Result<Vec<String>, String> {
    let s = state(&place.data)?;
    if let Some(n) = name.filter(|n| !s.catalogues.iter().any(|c| c.name == *n)) {
        return Err(none_named(n, &s));
    }
    let mut said = Vec::new();
    for c in s.catalogues.iter().filter(|c| name.is_none_or(|n| n == c.name)) {
        // One that is away does not keep the others from being read, and stays as it was read last.
        said.push(again(place, c).map_or_else(|e| e, |r| r.said));
    }
    if said.is_empty() {
        said.push("No catalogue is added: plugin catalogue add ADDRESS.".into());
    }
    Ok(said)
}

/// A catalogue read again.
pub struct Again {
    pub said: String,
    /// Whether all that was installed from it could be compared: an entry's own repository may be away.
    pub whole: bool,
}

/// One catalogue read again: what is said of it, or that it was not read.
pub fn again(place: &Place, c: &Catalogue) -> Result<Again, String> {
    refresh_one(place, c).map_err(|e| format!("{} was not read again, and stays as it was: {e}.", c.name))
}

/// Whether another one is there now, and what is said of it; or why that could not be asked.
type Newer = Result<Option<String>, String>;

fn refresh_one(place: &Place, c: &Catalogue) -> Result<Again, String> {
    let temp = Temp::new(&root(&place.data))?;
    let (tree, index) = read(&c.address, c.reference.as_deref(), &temp.0, &place.agents)?;
    let mine: Vec<(String, Origin)> =
        origins(&place.data).into_iter().filter(|(_, o)| o.catalogue_address == c.address).collect();
    let looked: Vec<(String, String, Newer)> =
        mine.into_iter().map(|(n, o)| (n.clone(), o.sha256.clone(), newer(place, &tree, &index, &n, &o))).collect();
    let commit = tree.commit().map(str::to_string);
    let same = commit.is_some() && commit == c.commit;
    change(&place.data, |s| {
        // Removed, or added again from elsewhere, while it was read.
        let Some(kept) = s.catalogues.iter_mut().find(|k| k.name == c.name && k.address == c.address) else {
            return Err("it was removed meanwhile".into());
        };
        swap(&temp.0, &root(&place.data).join("read").join(&c.name))?;
        (kept.commit, kept.read) = (commit.clone(), now());
        for (name, was, newer) in &looked {
            // What could not be asked is not known to be another. Not where it was installed anew while this looked at
            // what was there before.
            if let Ok(newer) = newer
                && let Some(o) = s.installed.get_mut(name).filter(|o| o.sha256 == *was)
            {
                o.newer.clone_from(newer);
            }
        }
        Ok(())
    })?;
    let at = commit.map(|c| format!(" at commit {}", short(&c))).unwrap_or_default();
    let mut line = format!("{}: {}{at}{}", c.name, count(index.entries.len()), if same { ", as before." } else { "." });
    let whole = looked.iter().all(|(_, _, newer)| newer.is_ok());
    for (name, _, newer) in looked {
        if let Some(what) = newer.unwrap_or_else(Some) {
            line.push_str(&format!("\n  {name}: {what}."));
        }
    }
    Ok(Again { said: line, whole })
}

/// What is said of an installed plugin when its catalogue has another one now.
fn newer(place: &Place, tree: &Tree, index: &Index, name: &str, o: &Origin) -> Newer {
    let Some(e) = index.entries.iter().find(|e| e.name == name) else {
        return Ok(Some("its catalogue lists it no more".into()));
    };
    Ok(match &e.repo {
        None => {
            let temp = Temp::new(&root(&place.data))?;
            let built = show::build(tree, e, &temp.0.join("it"));
            match built {
                Ok(b) if b.sha256 == o.sha256 => None,
                Ok(_) => Some(format!("there is another version: plugin update {name} shows what changed")),
                Err(why) => Some(format!("the one there now cannot be installed: {why}")),
            }
        }
        // In a repository of its own: only its commit is asked for, and nothing at all when the catalogue names it.
        Some(repo) => {
            let there = match &e.commit {
                Some(c) => Ok(c.clone()),
                None => fetch::newest(repo, &Want::of(e.reference.as_deref(), None), &root(&place.data)),
            };
            match there {
                Ok(c) if o.commit.as_ref() == Some(&c) && o.address == *repo && o.path == e.path => None,
                Ok(_) => Some(format!("there may be another version: plugin update {name} shows what changed")),
                Err(why) => return Err(format!("its repository could not be asked: {why}")),
            }
        }
    })
}

/// A catalogue's entries as last read.
fn index_of(data: &Path, c: &Catalogue) -> Result<Index, String> {
    let file = root(data).join("read").join(&c.name).join("index.json");
    std::fs::read(&file)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .map_err(|e| {
            format!("The catalogue {} does not read ({e}): plugin catalogue refresh {} reads it again.", c.name, c.name)
        })
}

/// A catalogue with what it lists, or why that does not read.
pub type Listed = (Catalogue, Result<Vec<Entry>, String>);

/// Every catalogue with its entries, as last read. Nothing is fetched.
pub fn listed(data: &Path) -> Result<Vec<Listed>, String> {
    Ok(all(data)?
        .into_iter()
        .map(|c| {
            let i = index_of(data, &c).map(|i| i.entries);
            (c, i)
        })
        .collect())
}

/// The entries that have every word, those with it in their names first. Nothing is fetched.
pub fn search(listed: &[Listed], words: &str) -> Vec<(String, Entry)> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<(bool, String, Entry)> = Vec::new();
    for (c, entries) in listed {
        for e in entries.iter().flatten() {
            let (name, rest) =
                (e.name.to_lowercase(), format!("{} {} {}", e.description, c.name, e.kind.name()).to_lowercase());
            if words.iter().all(|w| name.contains(w.as_str()) || rest.contains(w.as_str())) {
                let named = !words.is_empty() && words.iter().any(|w| name.contains(w.as_str()));
                found.push((!named, c.name.clone(), e.clone()));
            }
        }
    }
    found.sort_by(|a, b| (a.0, &a.2.name, &a.1).cmp(&(b.0, &b.2.name, &b.1)));
    found.into_iter().map(|(_, c, e)| (c, e)).collect()
}

/// `NAME` or `NAME@CATALOGUE`, as an entry's name is typed.
pub fn named(spec: &str) -> Option<(&str, Option<&str>)> {
    match spec.split_once('@') {
        Some((n, c)) => (is_name(n) && is_name(c)).then_some((n, Some(c))),
        None => is_name(spec).then_some((spec, None)),
    }
}

/// The entry a spec names. A name that several catalogues have is not guessed at.
fn find(data: &Path, spec: &str) -> Result<(Catalogue, Entry), String> {
    let (name, of) = named(spec).ok_or_else(|| format!("{} is not NAME@CATALOGUE.", text::line(spec, 80)))?;
    let s = state(data)?;
    if s.catalogues.is_empty() {
        return Err("No catalogue is added: plugin catalogue add ADDRESS.".into());
    }
    if let Some(c) = of.filter(|c| !s.catalogues.iter().any(|k| k.name == **c)) {
        return Err(none_named(c, &s));
    }
    let mut found = Vec::new();
    for c in s.catalogues.iter().filter(|c| of.is_none_or(|o| o == c.name)) {
        // One that does not read is only said when it is the one that was named.
        let index = match index_of(data, c) {
            Ok(i) => i,
            Err(e) if of.is_some() => return Err(e),
            Err(_) => continue,
        };
        if let Some(e) = index.entries.into_iter().find(|e| e.name == name) {
            found.push((c.clone(), e));
        }
    }
    if found.len() > 1 {
        let all: Vec<String> =
            found.iter().map(|(c, e)| format!("{}@{} (from {})", e.name, c.name, c.address)).collect();
        return Err(format!("{} catalogues have a {name}: say which, {}.", found.len(), all.join(" or ")));
    }
    found.pop().ok_or_else(|| {
        let none = match of {
            Some(c) => format!("The catalogue {c} has no {name}"),
            None => format!("No catalogue here has a {name}"),
        };
        format!("{none}: plugin search finds what there is.")
    })
}

/// What was shown of an entry, kept beside its files until it is installed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub name: String,
    pub catalogue: String,
    pub catalogue_address: String,
    pub kind: Kind,
    pub version: String,
    pub description: String,
    pub address: String,
    pub path: String,
    pub commit: Option<String>,
    /// The hash of its files as they would be installed: what is installed has this one.
    pub sha256: String,
    pub programs: Vec<String>,
    pub left_out: Vec<String>,
}

fn shown_at(data: &Path, name: &str) -> (PathBuf, PathBuf) {
    let dir = root(data).join("shown").join(name);
    (dir.join("it"), dir.join("shown.json"))
}

/// What was last shown under a name, when it was of this catalogue's.
pub fn last_shown(data: &Path, name: &str, catalogue_address: &str) -> Option<Shown> {
    let text = std::fs::read(shown_at(data, name).1).ok()?;
    let s: Shown = serde_json::from_slice(&text).ok()?;
    (s.name == name && s.catalogue_address == catalogue_address).then_some(s)
}

/// The plugin installed under a name (in any capitals), and whether this catalogue's.
fn standing(data: &Path, name: &str, catalogue_address: &str) -> Result<Option<Origin>, String> {
    let dir = crate::plugins::dir(data);
    let there = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.eq_ignore_ascii_case(name));
    let Some(there) = there else { return Ok(None) };
    match origins(data).remove(&there) {
        Some(o) if there == name && o.catalogue_address == catalogue_address => Ok(Some(o)),
        o => {
            let from =
                o.map_or("it did not come from this catalogue".into(), |o| format!("from {}", o.catalogue_address));
            Err(format!(
                "A plugin {there} is installed already ({from}). It is not replaced by another's of its name: remove it first (plugin remove {there})."
            ))
        }
    }
}

fn origin(c: &Catalogue, shown: &Shown) -> Origin {
    Origin {
        catalogue: c.name.clone(),
        catalogue_address: c.address.clone(),
        address: shown.address.clone(),
        path: shown.path.clone(),
        commit: shown.commit.clone(),
        sha256: shown.sha256.clone(),
        newer: None,
    }
}

/// Installs an entry as it was shown: `sha256` is the hash the person was shown with it. `yours`: the plugins they have
/// on; an update of one of those is trusted as it was shown. What is said of it.
pub fn install(place: &Place, spec: &str, sha256: &str, yours: &[String]) -> Result<String, String> {
    let data = &place.data;
    let (c, e) = find(data, spec)?;
    let again = format!("plugin show {}@{} shows it as it is now", e.name, c.name);
    let shown = last_shown(data, &e.name, &c.address)
        .ok_or_else(|| format!("{} was not installed: it was not shown to you yet. {again}.", e.name))?;
    let (files, note) = shown_at(data, &e.name);
    let hash = |dir: &Path| crate::hook_trust::folder_hash(dir).unwrap_or_default();
    if !shown.sha256.eq_ignore_ascii_case(sha256.trim()) || hash(&files) != shown.sha256 {
        return Err(format!(
            "{} was not installed: it is not what you were shown (sha256 {}). {again}.",
            e.name,
            text::line(sha256, 64)
        ));
    }
    let plugins = crate::plugins::dir(data);
    let new = Temp::new(&plugins)?;
    let copy = new.0.join("it");
    crate::plugins::copy_tree(&files, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
    if hash(&copy) != shown.sha256 {
        return Err(format!("{} was not installed: its files changed while they were copied. {again}.", e.name));
    }
    let replaced = change(data, |s| {
        let had = standing(data, &e.name, &c.address)?;
        // Written down first: ended in between, it would be a plugin of no catalogue's, whose text is not held back.
        let before = s.clone();
        s.installed.insert(e.name.clone(), origin(&c, &shown));
        save(data, s)?;
        if let Err(why) = swap(&copy, &plugins.join(&e.name)) {
            save(data, &before)?;
            return Err(why);
        }
        if had.is_some() && yours.contains(&e.name) {
            // The hash that was shown, not one taken of the folder now: whatever comes in between is not trusted.
            crate::plugins::trust_hash(data, &e.name, &shown.sha256).map_err(|e| format!("it is not trusted: {e}"))?;
        }
        Ok(had.is_some())
    })?;
    if let Some(dir) = note.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let at = shown.commit.as_deref().map(|c| format!(" at commit {}", short(c))).unwrap_or_default();
    let how = match (yours.contains(&e.name), replaced) {
        (true, true) => "It is on, and trusted as it was shown: a new session uses all of it.".to_string(),
        // Its name was left in the settings: that was of another plugin.
        (true, false) => format!("Nothing of it is used until you trust it: plugin enable {} does.", e.name),
        (false, _) => {
            format!("It is off, and nothing of it runs: plugin enable {} trusts it as it is and turns it on.", e.name)
        }
    };
    let did = if replaced { "Updated" } else { "Installed" };
    Ok(format!("{did} {} from {}{at}, as it was shown (sha256 {}). {how}", e.name, c.name, shown.sha256))
}

/// What the faces are told of the catalogues: `sources`, and their entries, `items`, at most `most` of them.
pub fn told(data: &Path, most: usize) -> serde_json::Value {
    let all = match listed(data) {
        Ok(all) => all,
        Err(e) => return json!({"sources": [], "items": [], "more": 0, "error": e}),
    };
    let from = origins(data);
    let sources: Vec<_> = all
        .iter()
        .map(|(c, e)| {
            json!({"name": c.name, "address": c.address, "commit": c.commit, "read": c.read,
                   "entries": e.as_ref().map_or(0, Vec::len), "error": e.as_ref().err()})
        })
        .collect();
    let found = search(&all, "");
    let more = found.len().saturating_sub(most);
    let items: Vec<_> = found
        .into_iter()
        .take(most)
        .map(|(catalogue, e)| {
            let address = all.iter().find(|(c, _)| c.name == catalogue).map_or("", |(c, _)| c.address.as_str());
            let mine = from.get(&e.name).filter(|o| o.catalogue_address == address);
            json!({"name": e.name, "catalogue": catalogue, "kind": e.kind.name(), "description": e.description,
                   "version": e.version, "from": e.repo.as_deref().unwrap_or(address),
                   "installed": mine.is_some(), "newer": mine.and_then(|o| o.newer.as_deref())})
        })
        .collect();
    json!({"sources": sources, "items": items, "more": more})
}
