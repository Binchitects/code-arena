//! What a project depends on, by its lock files and manifests: Cargo.lock, package-lock.json, go.mod and go.sum,
//! requirements.txt, poetry.lock and uv.lock at its top. A file that cannot be read whole says so and gives nothing;
//! the others are read all the same.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

/// Whose packages they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Program {
    Cargo,
    Npm,
    Go,
    Python,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Program::Cargo => "cargo",
            Program::Npm => "npm",
            Program::Go => "go",
            Program::Python => "python",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub program: Program,
    pub name: String,
    /// Empty where only a manifest names it, with no version held.
    pub version: String,
    /// The project asks for it itself, not only another package.
    pub direct: bool,
}

/// All that was read.
#[derive(Debug, Default)]
pub struct Read {
    pub packages: Vec<Package>,
    /// The files read, by name.
    pub files: Vec<&'static str>,
    /// Those that could not be, each with why.
    pub troubles: Vec<String>,
    /// What a file that was read names besides and was not looked into, each said.
    pub left_out: Vec<String>,
}

impl Read {
    /// The versions held of a package; Python's names are compared as its own tools do.
    pub fn versions(&self, program: Program, name: &str) -> BTreeSet<String> {
        let same = |p: &&Package| p.program == program && is_name(program, &p.name, name);
        self.packages.iter().filter(same).map(|p| p.version.clone()).collect()
    }
}

/// Whether two names are the same package's.
pub fn is_name(program: Program, a: &str, b: &str) -> bool {
    match program {
        Program::Python => python_name(a) == python_name(b),
        _ => a == b,
    }
}

fn python_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        let c = if matches!(c, '_' | '.') { '-' } else { c.to_ascii_lowercase() };
        if c != '-' || !out.ends_with('-') {
            out.push(c);
        }
    }
    out
}

/// The largest lock file read.
const MOST: u64 = 64 << 20;

type Found = Result<Vec<Package>, String>;

pub fn read(root: &Path) -> Read {
    let mut all = Read::default();
    let text = |name: &str| -> Option<Result<String, String>> {
        let path = root.join(name);
        let m = std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file)?;
        if m.len() > MOST {
            return Some(Err("it is too large to be read".into()));
        }
        Some(std::fs::read_to_string(&path).map_err(|e| e.to_string()))
    };
    let beside = |name: &str| text(name).and_then(Result::ok).unwrap_or_default();
    let mut take = |name: &'static str, read: &dyn Fn(&str) -> Found| match text(name).map(|t| t.and_then(|t| read(&t)))
    {
        None => {}
        Some(Ok(found)) => {
            all.files.push(name);
            all.packages.extend(found);
        }
        Some(Err(why)) => all.troubles.push(format!("{name} could not be read: {why}")),
    };
    take("Cargo.lock", &cargo);
    take("package-lock.json", &|t| npm(t, &beside("package.json")));
    take("go.mod", &|t| go(t, &beside("go.sum")));
    let asked = beside("pyproject.toml");
    take("poetry.lock", &|t| python_lock(t, &asked));
    take("uv.lock", &|t| python_lock(t, &asked));
    take("requirements.txt", &|t| Ok(requirements(t)));
    let more = text("requirements.txt").and_then(Result::ok).map(|t| included(&t)).unwrap_or_default();
    all.left_out.extend(
        more.iter()
            .map(|f| format!("requirements.txt takes in {f}, which was not read: what it lists is not known here.")),
    );
    // The same package of two files (a lock and a list beside it) is one.
    let mut seen: BTreeMap<(Program, String, String), usize> = BTreeMap::new();
    let mut once: Vec<Package> = Vec::new();
    for p in std::mem::take(&mut all.packages) {
        let name = if p.program == Program::Python { python_name(&p.name) } else { p.name.clone() };
        match seen.get(&(p.program, name.clone(), p.version.clone())) {
            Some(at) => once[*at].direct |= p.direct,
            None => {
                seen.insert((p.program, name, p.version.clone()), once.len());
                once.push(p);
            }
        }
    }
    once.sort_by(|a, b| (a.program, &a.name, &a.version).cmp(&(b.program, &b.name, &b.version)));
    all.packages = once;
    all
}

/// A table of a TOML file: its head (empty: the top of the file), whether it is one of a list, and its keys with
/// their values as they are written.
#[derive(Debug, Default)]
struct Table {
    head: String,
    keys: Vec<(String, String)>,
}

impl Table {
    fn raw(&self, key: &str) -> Option<&str> {
        self.keys.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    fn string(&self, key: &str) -> Option<String> {
        strings(self.raw(key)?).into_iter().next()
    }
}

/// How far a value reaches: whether a list, a table or a string is still open after `text`.
fn open(text: &str) -> bool {
    let (mut depth, mut chars) = (0i32, text.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '#' => while chars.next_if(|c| *c != '\n').is_some() {},
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            '"' | '\'' => {
                let mut run = 1;
                while run < 3 && chars.next_if_eq(&c).is_some() {
                    run += 1;
                }
                if run == 2 {
                    continue;
                }
                let mut closing = 0;
                loop {
                    let Some(n) = chars.next() else { return true };
                    if n == '\\' && c == '"' {
                        chars.next();
                        closing = 0;
                    } else if n == c {
                        closing += 1;
                        if closing == run {
                            break;
                        }
                    } else {
                        closing = 0;
                    }
                }
            }
            _ => {}
        }
    }
    depth > 0
}

/// The strings in a value, in order.
fn strings(raw: &str) -> Vec<String> {
    let (mut out, mut chars) = (Vec::new(), raw.chars());
    while let Some(c) = chars.next() {
        if c == '#' {
            chars.by_ref().find(|c| *c == '\n');
        }
        if c != '"' && c != '\'' {
            continue;
        }
        let mut s = String::new();
        while let Some(n) = chars.next() {
            match n {
                '\\' if c == '"' => s.extend(chars.next()),
                n if n == c => break,
                n => s.push(n),
            }
        }
        out.push(s);
    }
    out
}

/// The tables of a TOML file, as far as lock files and project files need it.
fn tables(text: &str) -> Result<Vec<Table>, String> {
    let mut all = vec![Table::default()];
    let mut lines = text.lines().enumerate();
    while let Some((n, line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let wrong = || format!("line {} is not as such a file is written", n + 1);
        if line.starts_with('[') {
            let end = line.rfind(']').ok_or_else(wrong)?;
            let head: String = line[..end].trim_matches(['[', ']', ' ']).replace(['"', '\''], "");
            all.push(Table { head, keys: vec![] });
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(wrong)?;
        // Marks of an unfinished merge (`=======`, `<<<<<<<`) are no keys.
        let key = key.trim().trim_matches(['"', '\'']).to_string();
        if key.is_empty() || key.contains(['<', '>']) {
            return Err(wrong());
        }
        let mut value = value.trim().to_string();
        while open(&value) {
            let (_, more) = lines.next().ok_or_else(|| format!("line {} begins a value that does not end", n + 1))?;
            value.push('\n');
            value.push_str(more);
        }
        if let Some(t) = all.last_mut() {
            t.keys.push((key, value));
        }
    }
    Ok(all)
}

/// The packages of a lock file: name and version of each, or why one has none.
fn locked(all: &[Table]) -> Result<Vec<(String, String, &Table)>, String> {
    let of = |t: &&Table| t.head == "package";
    all.iter()
        .filter(of)
        .map(|t| {
            let name = t.string("name").ok_or("a package in it has no name")?;
            Ok((name.clone(), t.string("version").unwrap_or_default(), t))
        })
        .collect()
}

fn cargo(text: &str) -> Found {
    let all = tables(text)?;
    let packages = locked(&all)?;
    // One with no source is of the workspace: what it depends on is asked for by the project.
    let own = |t: &Table| t.raw("source").is_none();
    let mut asked: BTreeSet<(String, Option<String>)> = BTreeSet::new();
    for (.., t) in packages.iter().filter(|(.., t)| own(t)) {
        for d in strings(t.raw("dependencies").unwrap_or_default()) {
            let mut words = d.split(' ');
            asked.insert((words.next().unwrap_or_default().to_string(), words.next().map(str::to_string)));
        }
    }
    Ok(packages
        .iter()
        .filter(|(.., t)| !own(t))
        .map(|(name, version, _)| Package {
            program: Program::Cargo,
            direct: asked.contains(&(name.clone(), None)) || asked.contains(&(name.clone(), Some(version.clone()))),
            name: name.clone(),
            version: version.clone(),
        })
        .collect())
}

fn npm(text: &str, manifest: &str) -> Found {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("it is no JSON ({e})"))?;
    let kinds = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];
    let asked_in = |v: &Value| -> BTreeSet<String> {
        kinds.iter().filter_map(|k| v[*k].as_object()).flat_map(|o| o.keys().cloned()).collect()
    };
    let package = |name: &str, version: &Value, direct: bool| Package {
        program: Program::Npm,
        name: name.to_string(),
        version: version.as_str().unwrap_or_default().to_string(),
        direct,
    };
    if let Some(all) = v["packages"].as_object() {
        // The project and its workspaces are those not installed under node_modules.
        let own = |path: &str| !path.contains("node_modules/");
        let asked: BTreeSet<String> = all.iter().filter(|(p, _)| own(p)).flat_map(|(_, v)| asked_in(v)).collect();
        let name_of = |path: &str| path.rsplit("node_modules/").next().unwrap_or(path).to_string();
        return Ok(all
            .iter()
            .filter(|(path, v)| !own(path) && v["link"] != true)
            .map(|(path, v)| {
                let name = name_of(path);
                let top = path.matches("node_modules/").count() == 1;
                package(&name, &v["version"], top && asked.contains(&name))
            })
            .collect());
    }
    // The first layout: packages within packages, and what the project asks for only in its manifest.
    let Some(top) = v["dependencies"].as_object() else {
        return if v["lockfileVersion"].is_number() { Ok(vec![]) } else { Err("it lists no packages".into()) };
    };
    let asked = asked_in(&serde_json::from_str(manifest).unwrap_or(Value::Null));
    let mut out: Vec<Package> = top.iter().map(|(n, v)| package(n, &v["version"], asked.contains(n))).collect();
    let mut inner: Vec<&Value> = top.values().collect();
    while let Some(v) = inner.pop() {
        for (n, v) in v["dependencies"].as_object().into_iter().flatten() {
            out.push(package(n, &v["version"], false));
            inner.push(v);
        }
    }
    Ok(out)
}

fn go(text: &str, sum: &str) -> Found {
    let mut out: Vec<Package> = Vec::new();
    let mut within = false;
    if !text.lines().any(|l| l.trim_start().starts_with("module ")) {
        return Err("it names no module".into());
    }
    let mut put = |name: &str, version: &str, direct: bool| {
        out.push(Package { program: Program::Go, name: name.into(), version: version.into(), direct });
    };
    for line in text.lines().map(str::trim) {
        let of = match (within, line) {
            (true, ")") => {
                within = false;
                continue;
            }
            (true, l) => l,
            (false, l) if l.starts_with("require (") || l == "require(" => {
                within = true;
                continue;
            }
            (false, l) => match l.strip_prefix("require ") {
                Some(rest) => rest,
                None => continue,
            },
        };
        let (what, note) = of.split_once("//").unwrap_or((of, ""));
        let mut words = what.split_whitespace();
        match (words.next(), words.next()) {
            (Some(name), Some(version)) if version.starts_with('v') => put(name, version, note.trim() != "indirect"),
            (None, _) => {}
            _ => return Err(format!("\"{line}\" in it is no requirement")),
        }
    }
    // What only go.sum names is needed by others; the same module may stand there in several versions, the last wins.
    let mut others: BTreeMap<&str, &str> = BTreeMap::new();
    for line in sum.lines() {
        let mut words = line.split_whitespace();
        if let (Some(name), Some(version)) = (words.next(), words.next())
            && !version.ends_with("/go.mod")
        {
            others.insert(name, version);
        }
    }
    let known: BTreeSet<String> = out.iter().map(|p| p.name.clone()).collect();
    for (name, version) in others.into_iter().filter(|(n, _)| !known.contains(*n)) {
        out.push(Package { program: Program::Go, name: name.into(), version: version.into(), direct: false });
    }
    Ok(out)
}

/// The name at the head of a requirement ("requests[socks]>=2 ; python_version > '3.8'").
fn required(line: &str) -> Option<String> {
    let name: String =
        line.trim().chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    name.starts_with(char::is_alphanumeric).then_some(name)
}

/// The files a requirements file takes in: `-r other.txt`, `--constraint=limits.txt`.
fn included(text: &str) -> Vec<String> {
    let of = |line: &str| {
        let line = line.split(" #").next().unwrap_or("").trim();
        let rest = ["--requirement", "--constraint", "-r", "-c"].iter().find_map(|o| line.strip_prefix(o))?;
        let file = rest.trim_start_matches(['=', ' ', '\t']).trim();
        let shown: String = file.chars().filter(|c| !c.is_control()).take(160).collect();
        (!shown.is_empty()).then_some(shown)
    };
    text.lines().filter_map(of).collect()
}

fn requirements(text: &str) -> Vec<Package> {
    let mut out = Vec::new();
    for line in text.lines() {
        // A comment; an option (`-r other.txt`, `--hash`); a place in the network or on the disk.
        let line = line.split(" #").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with(['#', '-', '.', '/']) || line.contains("://") && !line.contains('@') {
            continue;
        }
        let Some(name) = required(line) else { continue };
        let held = line.split_once("==").map(|(_, v)| v.trim_start_matches('=').trim());
        let end = |c: char| c.is_whitespace() || matches!(c, ';' | ',' | '\\');
        let version = held.and_then(|v| v.split(end).next()).unwrap_or_default().to_string();
        out.push(Package { program: Program::Python, name, version, direct: true });
    }
    out
}

fn python_lock(text: &str, project: &str) -> Found {
    let all = tables(text)?;
    let packages = locked(&all)?;
    let mut asked: BTreeSet<String> = BTreeSet::new();
    for t in tables(project).unwrap_or_default() {
        let poetry = t.head == "tool.poetry.dependencies"
            || t.head == "tool.poetry.dev-dependencies"
            || t.head.starts_with("tool.poetry.group.") && t.head.ends_with(".dependencies");
        if poetry {
            asked.extend(t.keys.iter().map(|(k, _)| python_name(k)).filter(|k| k != "python"));
        }
        let lists = match t.head.as_str() {
            "project" => t.keys.iter().filter(|(k, _)| k == "dependencies").collect::<Vec<_>>(),
            "tool.uv" => t.keys.iter().filter(|(k, _)| k == "dev-dependencies").collect(),
            "project.optional-dependencies" | "dependency-groups" => t.keys.iter().collect(),
            _ => vec![],
        };
        let named = lists.iter().flat_map(|(_, v)| strings(v)).filter_map(|r| required(&r));
        asked.extend(named.map(|n| python_name(&n)));
    }
    // The project itself is in uv's file too, by where it is.
    let own = |t: &Table| t.raw("source").is_some_and(|s| s.contains("virtual") || s.contains("editable"));
    Ok(packages
        .into_iter()
        .filter(|(.., t)| !own(t))
        .map(|(name, version, _)| Package {
            program: Program::Python,
            direct: asked.contains(&python_name(&name)),
            name,
            version,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("temp");
        for (name, text) in files {
            std::fs::write(d.path().join(name), text).expect("write");
        }
        d
    }

    fn said(r: &Read) -> Vec<String> {
        let one = |p: &Package| format!("{} {}{}", p.name, p.version, if p.direct { "" } else { " (by others)" });
        r.packages.iter().map(one).collect()
    }

    #[test]
    fn cargos() {
        let lock = r#"# made by cargo
version = 4

[[package]]
name = "app"
version = "0.1.0"
dependencies = [
 "anyhow",
 "rand 0.8.5",
]

[[package]]
name = "anyhow"
version = "1.0.80"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "ab"

[[package]]
name = "rand"
version = "0.8.5"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "rand"
version = "0.9.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        let r = read(folder(&[("Cargo.lock", lock)]).path());
        assert_eq!(said(&r), ["anyhow 1.0.80", "rand 0.8.5", "rand 0.9.0 (by others)"]);
        assert_eq!(r.versions(Program::Cargo, "rand").len(), 2);
        assert!(r.troubles.is_empty());
    }

    #[test]
    fn npms_two_layouts() {
        let new = r#"{"lockfileVersion": 3, "packages": {
            "": {"dependencies": {"left": "^1"}, "devDependencies": {"@a/b": "2"}},
            "lib/x": {"dependencies": {"mid": "1"}}, "node_modules/x": {"link": true, "resolved": "lib/x"},
            "node_modules/left": {"version": "1.2.3"}, "node_modules/@a/b": {"version": "2.0.0"},
            "node_modules/mid": {"version": "1.0.0"},
            "node_modules/left/node_modules/mid": {"version": "0.9.0"}}}"#;
        let r = read(folder(&[("package-lock.json", new)]).path());
        assert_eq!(said(&r), ["@a/b 2.0.0", "left 1.2.3", "mid 0.9.0 (by others)", "mid 1.0.0"]);
        let old = r#"{"lockfileVersion": 1, "dependencies": {"left": {"version": "1.2.3",
            "dependencies": {"mid": {"version": "0.9.0"}}}}}"#;
        let r =
            read(folder(&[("package-lock.json", old), ("package.json", r#"{"dependencies": {"left": "1"}}"#)]).path());
        assert_eq!(said(&r), ["left 1.2.3", "mid 0.9.0 (by others)"]);
    }

    #[test]
    fn gos() {
        let m = "module example.com/app\n\ngo 1.22\n\nrequire example.com/one v1.0.0\n\nrequire (\n\texample.com/two v2.1.0\n\texample.com/three v0.1.0 // indirect\n)\n";
        let sum = "example.com/one v1.0.0 h1:a=\nexample.com/one v1.0.0/go.mod h1:b=\nexample.com/four v0.4.0 h1:c=\n";
        let r = read(folder(&[("go.mod", m), ("go.sum", sum)]).path());
        assert_eq!(
            said(&r),
            [
                "example.com/four v0.4.0 (by others)",
                "example.com/one v1.0.0",
                "example.com/three v0.1.0 (by others)",
                "example.com/two v2.1.0"
            ]
        );
    }

    #[test]
    fn pythons_three_files() {
        let list = "# ours\nRequests[socks]==2.31.0 ; python_version > '3.8'\nflask>=2  # any\n-r more.txt\nhttps://example.com/x.whl\n";
        let r = read(folder(&[("requirements.txt", list)]).path());
        assert_eq!(said(&r), ["Requests 2.31.0", "flask "]);
        assert!(r.troubles.is_empty() && r.left_out.len() == 1, "{:?}", r.left_out);
        assert!(r.left_out[0].contains("more.txt, which was not read"), "{:?}", r.left_out);
        assert_eq!(included("-rbase.txt\n--constraint=a b.txt # x\n--hash=1\n-e .\n"), ["base.txt", "a b.txt"]);
        let poetry = "[[package]]\nname = \"requests\"\nversion = \"2.31.0\"\ndescription = \"a [b\"\nfiles = [\n    {file = \"x\", hash = \"y\"},\n]\n\n[package.dependencies]\nidna = \">=2\"\n\n[[package]]\nname = \"idna\"\nversion = \"3.0\"\n\n[metadata]\nlock-version = \"2.0\"\n";
        let project = "[tool.poetry.dependencies]\npython = \"^3.9\"\nRequests = \"^2\"\n";
        let r = read(folder(&[("poetry.lock", poetry), ("pyproject.toml", project)]).path());
        assert_eq!(said(&r), ["idna 3.0 (by others)", "requests 2.31.0"]);
        let uv = "version = 1\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\nsource = { virtual = \".\" }\ndependencies = [\n    { name = \"zope-interface\" },\n]\n\n[[package]]\nname = \"zope-interface\"\nversion = \"6.0\"\nsource = { registry = \"https://pypi.org/simple\" }\n\n[[package]]\nname = \"dev-tool\"\nversion = \"1.0\"\nsource = { registry = \"https://pypi.org/simple\" }\n";
        let project = "[project]\nname = \"app\"\ndescription = \"\"\"two\n[lines]\"\"\"\ndependencies = [\n  \"zope.interface>=5\", # needed\n]\n\n[tool.uv]\npackage = false\ndev-dependencies = [\"dev-tool\"]\n";
        let r = read(folder(&[("uv.lock", uv), ("pyproject.toml", project)]).path());
        assert_eq!(said(&r), ["dev-tool 1.0", "zope-interface 6.0"]);
        assert_eq!(r.versions(Program::Python, "Zope.Interface").len(), 1);
    }

    #[test]
    fn a_broken_file_is_named_and_the_others_are_read() {
        let d = folder(&[
            ("Cargo.lock", "[[package]]\nname = \"a\"\n<<<<<<< ours\nversion = \"1\"\n"),
            ("package-lock.json", "{\"packages\": {"),
            ("go.mod", "require (\n"),
            ("poetry.lock", "[[package]]\nname = \"a\"\nfiles = [\n"),
            ("uv.lock", "[[package]]\nversion = \"1\"\n"),
            ("requirements.txt", "flask==2.0\n"),
        ]);
        let r = read(d.path());
        assert_eq!(said(&r), ["flask 2.0"]);
        assert_eq!(r.troubles.len(), 5, "{:?}", r.troubles);
        assert!(r.troubles[0].contains("Cargo.lock") && r.troubles[0].contains("line 3"), "{:?}", r.troubles);
        assert_eq!(read(tempfile::tempdir().expect("temp").path()).packages, []);
    }
}
