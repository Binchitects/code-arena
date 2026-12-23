//! What a catalogue lists, read from its index file: `catalogue.json` at its top (or in `.code-arena-plugin/`), or the
//! `marketplace.json` an agent named in `compat.agents` keeps in its own plugin folder. One with no index lists the
//! folders in its `plugins/` and `skills/`.
//!
//! ```json
//! {"name": "team", "description": "What our team uses",
//!  "plugins": [{"name": "kit", "description": "…", "version": "1.2", "source": "./plugins/kit"},
//!              {"name": "other", "source": {"url": "https://…/other.git", "path": "sub", "commit": "40 digits"}}],
//!  "skills": [{"name": "tidy", "description": "…", "source": "./skills/tidy"}]}
//! ```
//!
//! It is a stranger's file: an entry that does not read, or that names a place an entry may not be in, is left out with
//! the reason, and every word kept of the rest has what is hidden in it written out.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{fetch, text};

/// The most of an index file that is read, and the most entries of one catalogue.
pub const MOST_BYTES: u64 = 2 * 1024 * 1024;
pub const MOST_ENTRIES: usize = 2_000;
/// The most that is kept of what was left out: the first ones say what is wrong.
const MOST_LEFT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Plugin,
    /// One skill's folder, installed as a plugin that holds just it.
    Skill,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Plugin => "plugin",
            Kind::Skill => "skill",
        }
    }
}

/// One thing a catalogue lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    /// Its folder, from the top of the repository it is in (nothing: the top itself).
    #[serde(default)]
    pub path: String,
    /// The repository it is in, when that is not the catalogue's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The branch or tag, or the commit, of that repository.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub entries: Vec<Entry>,
    /// What was left out, and why.
    #[serde(default)]
    pub left_out: Vec<String>,
}

impl Index {
    /// Adds an entry unless one has its name already: two names that differ in capitals only are one folder on many
    /// computers.
    pub fn put(&mut self, e: Entry) {
        if self.entries.iter().any(|o| o.name.eq_ignore_ascii_case(&e.name)) {
            self.leave(format!("{}: listed twice, the first is taken", e.name));
        } else if self.entries.len() >= MOST_ENTRIES {
            if !self.left_out.iter().any(|l| l.starts_with("the rest")) {
                self.left_out.push(format!("the rest: a catalogue lists at most {MOST_ENTRIES}"));
            }
        } else {
            self.entries.push(e);
        }
    }

    /// Says of one that it is left out.
    pub fn leave(&mut self, why: String) {
        if self.left_out.len() < MOST_LEFT {
            self.left_out.push(why);
        }
    }
}

/// Whether a name can be an entry's: a plugin's folder's name, of a length a folder may have.
pub fn is_name(name: &str) -> bool {
    name.len() <= 64 && crate::plugins::is_name(name)
}

/// Reads an index file.
pub fn parse(bytes: &[u8]) -> Result<Index, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("its index does not read as JSON ({e})"))?;
    let word = |v: &Value, most: usize| text::line(v.as_str().unwrap_or(""), most);
    let mut index = Index {
        name: word(&v["name"], 64),
        description: word(v.get("description").unwrap_or(&v["metadata"]["description"]), 500),
        ..Default::default()
    };
    if !v["plugins"].is_array() && !v["skills"].is_array() {
        return Err("its index lists no \"plugins\" and no \"skills\"".into());
    }
    let base = v["metadata"]["pluginRoot"].as_str().unwrap_or("");
    for (key, kind) in [("plugins", Kind::Plugin), ("skills", Kind::Skill)] {
        for (n, item) in v[key].as_array().into_iter().flatten().enumerate() {
            let name = item["name"].as_str().unwrap_or("");
            if !is_name(name) {
                let said =
                    if name.is_empty() { format!("number {} of its {key}", n + 1) } else { text::line(name, 64) };
                index.leave(format!("{said}: not a name (letters, digits, - and _, at most 64)"));
                continue;
            }
            match source(item, name, kind, base) {
                Ok(at) => index.put(Entry {
                    name: name.to_string(),
                    kind,
                    description: word(&item["description"], 500),
                    version: word(&item["version"], 40),
                    ..at
                }),
                Err(why) => index.leave(format!("{name}: {why}")),
            }
        }
    }
    Ok(index)
}

/// Where an entry is, from its `source`: a folder of the catalogue (`"./plugins/kit"`), or a git repository
/// (`{"url", "path"?, "ref"?, "commit"?}`, or `{"repo": "owner/name"}` of the best known host).
fn source(item: &Value, name: &str, kind: Kind, base: &str) -> Result<Entry, String> {
    let entry = |path: String| Entry {
        name: String::new(),
        kind,
        description: String::new(),
        version: String::new(),
        path,
        repo: None,
        reference: None,
        commit: None,
    };
    let s = &item["source"];
    if s.is_null() {
        return Ok(entry(format!("{}s/{name}", kind.name())));
    }
    if let Some(at) = s.as_str() {
        if at.contains(':') {
            return Ok(Entry { repo: Some(fetch::git_address(at)?), ..entry(String::new()) });
        }
        let at = if at.starts_with('.') || base.is_empty() { at.to_string() } else { format!("{base}/{at}") };
        return Ok(entry(folder(&at)?));
    }
    if !s.is_object() {
        return Err("its source is neither a folder nor a repository".into());
    }
    let path = folder(s["path"].as_str().unwrap_or(""))?;
    let repo = match (s["url"].as_str(), s["repo"].as_str()) {
        (Some(url), _) => Some(fetch::git_address(url)?),
        (None, Some(repo)) => {
            let plain = |p: &str| {
                !p.is_empty()
                    && !p.starts_with(['-', '.'])
                    && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            };
            match repo.split_once('/') {
                Some((owner, name)) if plain(owner) && plain(name) => {
                    Some(fetch::git_address(&format!("https://github.com/{owner}/{name}"))?)
                }
                _ => return Err("its repository is not written as owner/name".into()),
            }
        }
        (None, None) if s["path"].is_string() => None,
        _ => return Err("it is not in a folder or a git repository, and nothing else is taken".into()),
    };
    if repo.is_none() {
        return Ok(entry(path));
    }
    let commit = match s["commit"].as_str().or(s["sha"].as_str()) {
        Some(c) if fetch::is_commit(c) => Some(c.to_ascii_lowercase()),
        Some(_) => return Err("its commit is not a whole one (40 or 64 digits)".into()),
        None => None,
    };
    let reference = match s["ref"].as_str() {
        Some(r) if fetch::is_reference(r) => Some(r.to_string()),
        Some(_) => return Err("its ref is not a branch's or a tag's name".into()),
        None => None,
    };
    Ok(Entry { repo, commit, reference, ..entry(path) })
}

/// A folder inside a repository, as an entry names it: `./` before it and `/` after it taken off.
pub fn folder(at: &str) -> Result<String, String> {
    let mut at = at.trim_end_matches('/');
    while let Some(rest) = at.strip_prefix("./") {
        at = rest.trim_start_matches('/');
    }
    if at.is_empty() || at == "." {
        return Ok(String::new());
    }
    fetch::fits(at).map_err(|why| format!("its folder {} {why}", text::line(at, 80)))?;
    Ok(at.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_is_read_and_what_does_not_fit_is_left_out_with_the_reason() {
        let sha = "a".repeat(40);
        let v = serde_json::json!({"name": "team", "metadata": {"description": "Ours\u{202e}"}, "plugins": [
            {"name": "kit", "description": "A\nkit", "version": "1.2", "source": "./plugins/kit/"},
            {"name": "plain"},
            {"name": "Kit", "source": "./other"},
            {"name": "far", "source": {"source": "url", "url": "https://example.com/far.git", "path": "a/b", "sha": sha}},
            {"name": "hub", "source": {"source": "github", "repo": "owner/name", "ref": "v1"}},
            {"name": "up", "source": "../up"},
            {"name": "abs", "source": "/etc"},
            {"name": "runs", "source": "ext::sh -c x"},
            {"name": "opt", "source": {"url": "https://example.com/x.git", "ref": "--upload-pack=x"}},
            {"name": "short", "source": {"url": "https://example.com/x.git", "commit": "abc"}},
            {"name": "pkg", "source": {"source": "npm", "package": "x"}},
            {"name": "../../evil"}, {"description": "none"}, 7],
            "skills": [{"name": "tidy", "source": "skills/tidy"}]});
        let i = parse(v.to_string().as_bytes()).expect("read");
        assert_eq!((i.name.as_str(), i.description.as_str()), ("team", "Ours<U+202E>"));
        let names: Vec<&str> = i.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["kit", "plain", "far", "hub", "tidy"]);
        assert_eq!((i.entries[0].path.as_str(), i.entries[0].description.as_str()), ("plugins/kit", "A kit"));
        assert_eq!(i.entries[1].path, "plugins/plain");
        assert_eq!((i.entries[2].path.as_str(), i.entries[2].commit.as_deref()), ("a/b", Some(sha.as_str())));
        assert_eq!(i.entries[3].repo.as_deref(), Some("https://github.com/owner/name"));
        assert_eq!((i.entries[4].kind, i.entries[4].path.as_str()), (Kind::Skill, "skills/tidy"));
        assert_eq!(i.left_out.len(), 10, "{:?}", i.left_out);
        assert!(parse(b"{}").is_err() && parse(b"nothing").is_err());
    }

    #[test]
    fn a_list_with_no_end_of_what_does_not_fit_is_not_kept_whole() {
        let mut all = vec![serde_json::json!({}); 5_000];
        all.extend((0..MOST_ENTRIES + 10).map(|n| serde_json::json!({"name": format!("a{n}")})));
        let i = parse(serde_json::json!({"plugins": all}).to_string().as_bytes()).expect("read");
        assert_eq!((i.entries.len(), i.left_out.len()), (MOST_ENTRIES, MOST_LEFT + 1));
        assert!(i.left_out[MOST_LEFT].starts_with("the rest"));
    }

    #[test]
    fn a_common_root_for_the_plugins_is_put_before_their_folders() {
        let v = serde_json::json!({"metadata": {"pluginRoot": "./plugins"}, "plugins": [
            {"name": "a", "source": "a"}, {"name": "b", "source": "./b"}]});
        let i = parse(v.to_string().as_bytes()).expect("read");
        assert_eq!((i.entries[0].path.as_str(), i.entries[1].path.as_str()), ("plugins/a", "b"));
    }
}
