//! Coverage of the lines that changed. The reports are the project's own tools' (LCOV, Cobertura XML, a Go cover
//! profile), read here by a small reader that takes only what it needs: no XML library, no entity is expanded but the
//! five every XML has, and nothing is read past its limits. What a report says is set against the changed lines, so
//! that what is left is `src/a.rs: 40-52, 61 not run`. A tool that is installed is used; none is ever installed.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::code_index::affected::Changed;
use crate::code_index::{is_test, store_file};
use crate::project_check::{self as project, Js, Project, Runner, parent, quoted};

/// The largest report read, the most lines kept of all of them, and the longest tag of an XML one.
const LARGEST: u64 = 256 * 1024 * 1024;
const MOST_LINES: usize = 8_000_000;
const LONGEST_TAG: usize = 64 * 1024;
/// The files whose gaps are listed.
const MOST_SHOWN: usize = 40;

/// For each file, as a report names it with `/`: each line that can run, and whether it did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    files: HashMap<String, BTreeMap<usize, bool>>,
    /// The folders an XML report's names are from.
    sources: Vec<String>,
    lines: usize,
}

impl Report {
    fn line(&mut self, file: &str, line: usize, ran: bool) -> Result<(), String> {
        if line == 0 {
            return Ok(());
        }
        let lines = match self.files.get_mut(file) {
            Some(l) => l,
            None => self.files.entry(file.to_string()).or_default(),
        };
        if let Some(had) = lines.get_mut(&line) {
            *had |= ran;
            return Ok(());
        }
        self.lines += 1;
        if self.lines > MOST_LINES {
            return Err(format!("The coverage reports name more than {MOST_LINES} lines."));
        }
        lines.insert(line, ran);
        Ok(())
    }

    /// Reads another report into this one: a line counts as run when either says so.
    pub fn read(&mut self, file: &Path) -> Result<(), String> {
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        let meta = std::fs::metadata(file).map_err(|e| said(&e))?;
        if !meta.is_file() {
            return Err(said(&"it is no file"));
        }
        if meta.len() > LARGEST {
            return Err(said(&format!("a coverage report of more than {} MB is not read", LARGEST >> 20)));
        }
        let bytes = std::fs::read(file).map_err(|e| said(&e))?;
        self.take(&String::from_utf8_lossy(&bytes)).map_err(|e| said(&e))
    }

    /// The same of a report's text, its format told by how it begins.
    pub fn take(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim_start_matches('\u{feff}').trim_start();
        if text.starts_with("mode:") {
            self.go(text)
        } else if text.starts_with('<') {
            self.cobertura(text)
        } else if text.starts_with("TN:") || text.starts_with("SF:") {
            self.lcov(text)
        } else {
            Err("this is no LCOV, Cobertura XML or Go cover profile".into())
        }
    }

    fn lcov(&mut self, text: &str) -> Result<(), String> {
        let mut file = String::new();
        for l in text.lines() {
            if let Some(f) = l.strip_prefix("SF:") {
                file = f.trim().replace('\\', "/");
                self.files.entry(file.clone()).or_default();
            } else if let Some(d) = l.strip_prefix("DA:") {
                let mut parts = d.split(',');
                let line = parts.next().and_then(|n| n.trim().parse::<usize>().ok());
                let hits = parts.next().and_then(|n| n.trim().parse::<f64>().ok());
                match (line, hits) {
                    (Some(n), Some(h)) if !file.is_empty() => self.line(&file, n, h > 0.0)?,
                    _ => return Err(format!("a line of it is not LCOV: {:?}", l.chars().take(60).collect::<String>())),
                }
            } else if l.starts_with("end_of_record") {
                file.clear();
            }
        }
        Ok(())
    }

    /// `example.com/mod/pkg/a.go:3.14,5.2 1 0`: the lines of a block, its statements, how often it ran.
    fn go(&mut self, text: &str) -> Result<(), String> {
        for l in text.lines().skip(1).filter(|l| !l.trim().is_empty() && !l.starts_with("mode:")) {
            let read = || {
                let (file, rest) = l.rsplit_once(':')?;
                let mut parts = rest.split_whitespace();
                let (a, b) = parts.next()?.split_once(',')?;
                let line = |s: &str| s.split('.').next()?.parse::<usize>().ok();
                let (_, count) = (parts.next()?, parts.next()?.parse::<u64>().ok()?);
                Some((file, line(a)?, line(b)?, count))
            };
            let Some((file, a, b, count)) = read() else {
                return Err(format!("a line of it is no Go profile's: {:?}", l.chars().take(60).collect::<String>()));
            };
            if b.saturating_sub(a) > 1_000_000 {
                return Err("a block of it has more than a million lines".into());
            }
            let file = file.replace('\\', "/");
            for n in a..=b {
                self.line(&file, n, count > 0)?;
            }
        }
        Ok(())
    }

    fn cobertura(&mut self, text: &str) -> Result<(), String> {
        let mut file = String::new();
        let (mut seen, mut rest) = (false, text);
        while let Some(at) = rest.find('<') {
            rest = &rest[at..];
            // What holds no tags of its own is passed over whole: comments, CDATA, the document type.
            let skip = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>"), ("<!", ">")];
            if let Some((_, end)) = skip.iter().find(|(s, _)| rest.starts_with(s)) {
                let Some(to) = rest.find(end) else { return Err("the XML is cut off".into()) };
                rest = &rest[to + end.len()..];
                continue;
            }
            let bytes = rest.as_bytes();
            let (mut i, mut quote) = (1, None);
            while i < bytes.len() && i <= LONGEST_TAG {
                match (quote, bytes[i]) {
                    (None, b'>') => break,
                    (None, q @ (b'"' | b'\'')) => quote = Some(q),
                    (Some(q), c) if q == c => quote = None,
                    _ => {}
                }
                i += 1;
            }
            if i > LONGEST_TAG {
                return Err("a tag of the XML is longer than 64 KB".into());
            }
            if i >= bytes.len() {
                return Err("the XML is cut off".into());
            }
            let tag = &rest[1..i];
            rest = &rest[i + 1..];
            let name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
            match name {
                "coverage" => seen = true,
                "source" if !tag.ends_with('/') => {
                    let s = plain(rest[..rest.find('<').unwrap_or(0)].trim()).replace('\\', "/");
                    if !s.is_empty() && self.sources.len() < 100 && !self.sources.contains(&s) {
                        self.sources.push(s);
                    }
                }
                "class" => file = attr(tag, "filename").unwrap_or_default().replace('\\', "/"),
                "line" if seen && !file.is_empty() => {
                    let number = |n: &str| attr(tag, n).and_then(|v| v.trim().parse::<u64>().ok());
                    if let (Some(n), Some(h)) = (number("number"), number("hits")) {
                        self.line(&file.clone(), n as usize, h > 0)?;
                    }
                }
                _ => {}
            }
        }
        if seen { Ok(()) } else { Err("this XML is no Cobertura report".into()) }
    }

    pub fn is_empty(&self) -> bool {
        self.lines == 0
    }

    /// The lines of `path` (from `root`), for a report made in the project `dir`.
    fn of(&self, root: &Path, dir: &str, path: &str) -> Option<&BTreeMap<usize, bool>> {
        let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string();
        let abs = slashes(&root.join(path));
        let near = project::below(dir, path);
        let mut names = vec![path.to_string(), near.to_string(), format!("./{near}"), abs.clone()];
        for s in &self.sources {
            let s = s.trim_end_matches('/');
            // From the source to the file, whether the source is said whole or from the project's folder.
            for whole in [abs.as_str(), path, near] {
                names.extend(whole.strip_prefix(s).and_then(|p| p.strip_prefix('/')).map(str::to_string));
            }
        }
        if path.ends_with(".go") {
            names.extend(go_name(root, path));
        }
        if let Some(l) = names.iter().find_map(|n| self.files.get(n)) {
            return Some(l);
        }
        // Named from some other folder: taken when only one file ends so.
        let ends = |long: &str, short: &str| long.strip_suffix(short).is_some_and(|p| p.ends_with('/'));
        let mut like = self.files.iter().filter(|(f, _)| ends(f, near) || (f.contains('/') && ends(path, f)));
        match (like.next(), like.next()) {
            (Some((_, l)), None) => Some(l),
            _ => None,
        }
    }
}

/// A Go file as a profile names it: its module, then the path below it.
fn go_name(root: &Path, path: &str) -> Option<String> {
    let mut dir = parent(path);
    loop {
        if let Ok(text) = std::fs::read_to_string(root.join(dir).join("go.mod")) {
            let module = text.lines().find_map(|l| l.trim().strip_prefix("module "))?;
            return Some(format!("{}/{}", module.trim().trim_matches('"'), project::below(dir, path)));
        }
        if dir.is_empty() {
            return None;
        }
        dir = parent(dir);
    }
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = tag[from..].find(name).map(|a| a + from) {
        let before = tag[..at].chars().next_back().is_some_and(char::is_whitespace);
        let after = tag[at + name.len()..].trim_start();
        if before && let Some(v) = after.strip_prefix('=') {
            let v = v.trim_start();
            let q = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            return Some(plain(v[1..].split(q).next().unwrap_or("")));
        }
        from = at + name.len();
    }
    None
}

/// The five entities every XML has, and no other: what a report declares itself is left as it is written.
fn plain(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// What of a change the tests ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Covered {
    /// The changed lines not run, by file, both ends in.
    pub gaps: BTreeMap<String, Vec<(usize, usize)>>,
    /// Of the changed lines that can run: how many did, and how many there are.
    pub ran: usize,
    pub of: usize,
    /// Changed code files the report does not name.
    pub missing: Vec<String>,
}

const CODE: &[&str] = &[
    "rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "c", "cc", "cpp", "cs", "rb", "php",
    "swift", "scala",
];

/// A report set against what changed. `dir`: the project it was made in, from `root`.
pub fn covered(report: &Report, root: &Path, dir: &str, changed: &[Changed]) -> Covered {
    let mut out = Covered::default();
    for c in changed {
        if is_test(&c.path) || !CODE.iter().any(|e| c.path.rsplit_once('.').is_some_and(|(_, x)| x == *e)) {
            continue;
        }
        let Some(lines) = report.of(root, dir, &c.path) else {
            out.missing.push(c.path.clone());
            continue;
        };
        let all = [(1, usize::MAX)];
        let mut gaps: Vec<(usize, usize)> = Vec::new();
        for (a, b) in c.lines.as_deref().unwrap_or(&all) {
            // A gap goes on past lines that cannot run (blank, a comment), and ends at one that did or the change's end.
            let mut open = false;
            for (n, ran) in lines.range(*a..=*b) {
                out.of += 1;
                if *ran {
                    out.ran += 1;
                    open = false;
                    continue;
                }
                match gaps.last_mut() {
                    Some(g) if open => g.1 = *n,
                    _ => gaps.push((*n, *n)),
                }
                open = true;
            }
        }
        if !gaps.is_empty() {
            out.gaps.insert(c.path.clone(), gaps);
        }
    }
    out
}

impl Covered {
    /// Of the changed lines that can run, how many in a hundred did; all of them where there is none.
    pub fn percent(&self) -> f64 {
        if self.of == 0 { 100.0 } else { self.ran as f64 * 100.0 / self.of as f64 }
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (f, gaps) in self.gaps.iter().take(MOST_SHOWN) {
            let g: Vec<String> =
                gaps.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
            out.push_str(&format!("{f}: {} not run\n", g.join(", ")));
        }
        if self.gaps.len() > MOST_SHOWN {
            out.push_str(&format!("… and {} more files\n", self.gaps.len() - MOST_SHOWN));
        }
        for f in self.missing.iter().take(MOST_SHOWN) {
            out.push_str(&format!("{f}: not in the report\n"));
        }
        if self.of == 0 {
            out.push_str("None of the changed lines is one the report counts.");
        } else {
            // Rounded down: 99.6 is not all of them.
            out.push_str(&format!(
                "{} of {} changed lines that can run were run ({}%).",
                self.ran,
                self.of,
                self.percent().floor()
            ));
        }
        out
    }

    /// Kept for the review of the change, in the file [`kept_file`] names.
    pub fn keep(&self, data: &Path, root: &Path) -> std::io::Result<()> {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let gaps: serde_json::Map<String, Value> = self
            .gaps
            .iter()
            .map(|(f, g)| (f.clone(), json!(g.iter().map(|(a, b)| [a, b]).collect::<Vec<_>>())))
            .collect();
        ca_core::durable::write_private(&kept_file(data, root), json!({"at": at, "gaps": gaps}).to_string().as_bytes())
    }
}

/// Where a folder's gaps are kept: `<data>/coverage/`, under the name its index has.
pub fn kept_file(data: &Path, root: &Path) -> PathBuf {
    let name = store_file(data, root).file_name().map(PathBuf::from).unwrap_or_default();
    data.join("coverage").join(name)
}

/// How a project's coverage is measured: the command, for the project's folder, and where its report is then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measure {
    pub command: String,
    /// The report, or the folder below which it is.
    pub report: PathBuf,
    /// A command that makes the report of what was measured, run whether or not the tests passed.
    pub then: Option<String>,
    /// A command that ends well only where the tool is installed.
    pub probe: Option<String>,
    /// How to get the tool.
    pub get: &'static str,
}

/// Said where a project's coverage cannot be measured here.
pub const GIVE_ONE: &str =
    "Make an LCOV, Cobertura XML or Go cover profile with the project's own tool and give it with --report FILE.";

/// How `p`'s coverage is measured with the usual tool of its runner, the report made in `to` (a folder that is there).
pub fn measure(p: &Project, to: &Path) -> Result<Measure, String> {
    let file = |name: &str| to.join(name);
    let arg = |path: &Path| quoted(&path.to_string_lossy().replace('\\', "/"));
    let made = |command: String, report: PathBuf, probe: Option<&str>, get| {
        Ok(Measure { command, report, then: None, probe: probe.map(str::to_string), get })
    };
    match p.runner {
        Runner::Cargo => made(
            format!("cargo llvm-cov --workspace --lcov --output-path {}", arg(&file("lcov.info"))),
            file("lcov.info"),
            Some("cargo llvm-cov --version"),
            "cargo install cargo-llvm-cov",
        ),
        Runner::Pytest => made(
            format!("{} --cov=. --cov-report=xml:{}", p.whole, arg(&file("coverage.xml"))),
            file("coverage.xml"),
            Some("python3 -c \"import pytest_cov\""),
            "python3 -m pip install pytest-cov",
        ),
        Runner::Unittest => {
            let data = arg(&file("coverage.data"));
            let m = made(
                format!("python3 -m coverage run --data-file={data} {}", p.whole.trim_start_matches("python3 ")),
                file("coverage.xml"),
                Some("python3 -m coverage --version"),
                "python3 -m pip install coverage",
            )?;
            let xml = arg(&file("coverage.xml"));
            Ok(Measure { then: Some(format!("python3 -m coverage xml --data-file={data} -o {xml}")), ..m })
        }
        Runner::Go => made(
            format!("go test -coverprofile={} ./...", arg(&file("cover.out"))),
            file("cover.out"),
            None,
            "go is all it needs",
        ),
        Runner::Npm(Js::Jest) => made(
            format!("npx --no-install jest --coverage --coverageReporters=lcovonly --coverageDirectory={}", arg(to)),
            file("lcov.info"),
            None,
            "jest is all it needs: npm install",
        ),
        Runner::Npm(Js::Vitest) => made(
            format!(
                "npx --no-install vitest run --coverage --coverage.reporter=lcovonly --coverage.reportsDirectory={}",
                arg(to)
            ),
            file("lcov.info"),
            None,
            "npm install --save-dev @vitest/coverage-v8",
        ),
        Runner::Npm(Js::Node) => made(
            format!(
                "node --test --experimental-test-coverage --test-reporter=lcov --test-reporter-destination={}",
                arg(&file("lcov.info"))
            ),
            file("lcov.info"),
            None,
            "Node.js 22 or later is all it needs",
        ),
        Runner::Dotnet => made(
            format!("dotnet test --collect:\"XPlat Code Coverage\" --results-directory {}", arg(to)),
            to.to_path_buf(),
            None,
            "dotnet add package coverlet.collector, in each test project",
        ),
        Runner::Npm(Js::Other) => Err(format!("No coverage tool is known for this project's test script. {GIVE_ONE}")),
        Runner::Maven | Runner::Gradle => {
            Err(format!("What Maven and Gradle make themselves (JaCoCo) is not read here. {GIVE_ONE}"))
        }
    }
}

/// The reports at `at`: the file itself, or those below the folder (three deep, a hundred at most).
pub fn reports(at: &Path) -> Vec<PathBuf> {
    fn below(dir: &Path, deep: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let (p, Ok(t)) = (e.path(), e.file_type()) else { continue };
            if t.is_dir() && deep > 0 {
                below(&p, deep - 1, out);
            } else if t.is_file() && out.len() < 100 {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n.ends_with("cobertura.xml") || n == "lcov.info" || n == "coverage.xml" {
                    out.push(p);
                }
            }
        }
    }
    if at.is_file() {
        return vec![at.to_path_buf()];
    }
    let mut out = Vec::new();
    below(at, 3, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(text: &str) -> Report {
        let mut r = Report::default();
        r.take(text).expect("read");
        r
    }

    fn change(path: &str, lines: &[(usize, usize)]) -> Changed {
        Changed { path: path.into(), lines: Some(lines.to_vec()) }
    }

    const LCOV: &str = "TN:\nSF:src/a.rs\nFN:1,f\nDA:40,0\nDA:41,0\nDA:45,0,abc\nDA:50,3\nDA:61,0\nDA:90,0\nend_of_record\nSF:src/b.rs\nDA:1,1\nend_of_record\n";

    #[test]
    fn the_changed_lines_not_run_are_told_and_no_others() {
        let d = tempfile::tempdir().expect("temp");
        let c = covered(
            &report(LCOV),
            d.path(),
            "",
            &[
                change("src/a.rs", &[(38, 52), (60, 62)]),
                change("src/b.rs", &[(1, 1)]),
                change("src/new.rs", &[(1, 2)]),
                change("tests/it.rs", &[(1, 9)]),
                change("README.md", &[(1, 9)]),
            ],
        );
        assert_eq!(c.gaps["src/a.rs"], [(40, 45), (61, 61)], "past lines that cannot run");
        assert_eq!((c.ran, c.of), (2, 6));
        assert_eq!(
            c.text(),
            "src/a.rs: 40-45, 61 not run\nsrc/new.rs: not in the report\n2 of 6 changed lines that can run were run (33%)."
        );
        let whole = covered(&report(LCOV), d.path(), "", &[Changed::whole("src/a.rs")]);
        assert_eq!(whole.gaps["src/a.rs"], [(40, 45), (61, 90)]);
        assert_eq!(covered(&report(LCOV), d.path(), "", &[]).percent(), 100.0);
    }

    #[test]
    fn cobertura_is_read_by_its_tags_and_nothing_is_expanded() {
        let xml = "\u{feff}<?xml version=\"1.0\"?>\n<!DOCTYPE coverage [<!ENTITY a \"b\">]>\n<!-- <line number=\"9\" hits=\"0\"/> -->\n<coverage line-rate=\"0.5\"><sources><source>/w/x</source></sources><packages><package><classes><class name=\"a\" filename='pkg/a &amp; b.py' line-rate=\"1\"><methods/><lines><line number=\"1\" hits=\"1\"/><line hits=\"0\" number=\"2\" branch=\"true\"/></lines></class></classes></package></packages></coverage>";
        let r = report(xml);
        assert_eq!(r.sources, ["/w/x"]);
        assert_eq!(r.files["pkg/a & b.py"], BTreeMap::from([(1, true), (2, false)]));
        // An entity of the report's own is a name like any other.
        let r = report("<coverage><class filename=\"&lol;.py\"><line number=\"1\" hits=\"0\"/></class></coverage>");
        assert!(r.files.contains_key("&lol;.py"));
    }

    #[test]
    fn a_go_profile_names_its_files_by_their_module() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join("svc/pkg")).expect("mkdir");
        std::fs::write(d.path().join("svc/go.mod"), "module example.com/x\n\ngo 1.22\n").expect("write");
        let r = report("mode: set\nexample.com/x/pkg/a.go:3.14,5.2 1 0\nexample.com/x/pkg/a.go:7.1,7.9 1 1\n");
        let c = covered(&r, d.path(), "svc", &[change("svc/pkg/a.go", &[(4, 8)])]);
        assert_eq!((c.gaps["svc/pkg/a.go"].clone(), c.ran, c.of), (vec![(4, 5)], 1, 3));
    }

    #[test]
    fn a_file_is_found_however_the_report_names_it() {
        let d = tempfile::tempdir().expect("temp");
        let root = d.path();
        let abs = root.join("web/src/a.ts").to_string_lossy().into_owned();
        for name in ["web/src/a.ts", "src/a.ts", "./src/a.ts", "/elsewhere/web/src/a.ts", abs.as_str()] {
            let r = report(&format!("SF:{name}\nDA:1,0\n"));
            assert_eq!(covered(&r, root, "web", &[change("web/src/a.ts", &[(1, 1)])]).of, 1, "{name}");
        }
        // Two that end so: neither is taken.
        let r = report("SF:/a/src/a.ts\nDA:1,0\nSF:/b/src/a.ts\nDA:1,0\n");
        assert_eq!(covered(&r, root, "web", &[change("web/src/a.ts", &[(1, 1)])]).missing, ["web/src/a.ts"]);
    }

    #[test]
    fn broken_and_huge_reports_are_refused_with_why() {
        let bad = |t: &str| Report::default().take(t).expect_err("refused");
        assert!(bad("hello").contains("no LCOV"));
        assert!(bad("").contains("no LCOV"));
        assert!(bad("SF:a\nDA:x,1\n").contains("not LCOV"));
        assert!(bad("mode: set\na.go:zz 1 1\n").contains("no Go profile"));
        assert!(bad("mode: set\na.go:1.1,99999999.1 1 1\n").contains("million"));
        assert!(bad("<html><body/></html>").contains("no Cobertura"));
        assert!(bad("<coverage><class filename=\"a").contains("cut off"));
        assert!(bad("<!-- never").contains("cut off"));
        assert!(bad(&format!("<coverage a=\"{}\">", "x".repeat(LONGEST_TAG))).contains("longer than"));
        let d = tempfile::tempdir().expect("temp");
        let big = d.path().join("big.info");
        std::fs::File::create(&big).expect("make").set_len(LARGEST + 1).expect("grow");
        assert!(Report::default().read(&big).expect_err("too big").contains("256 MB"));
        assert!(Report::default().read(d.path()).is_err(), "a folder");
        // Broken text is read as it is, never a panic.
        std::fs::write(&big, b"SF:\xff\xfe\nDA:1,0\n").expect("write");
        Report::default().read(&big).expect("read");
    }

    #[test]
    fn the_gaps_are_kept_beside_the_index_by_its_name() {
        let d = tempfile::tempdir().expect("temp");
        let c = covered(&report(LCOV), d.path(), "", &[change("src/a.rs", &[(40, 61)])]);
        c.keep(d.path(), Path::new("/w/x")).expect("kept");
        let f = kept_file(d.path(), Path::new("/w/x"));
        assert_eq!(f.file_name(), store_file(d.path(), Path::new("/w/x")).file_name());
        let v: Value = serde_json::from_slice(&std::fs::read(f).expect("there")).expect("json");
        assert!(v["at"].as_u64().is_some_and(|t| t > 1_600_000_000));
        assert_eq!(v["gaps"], json!({"src/a.rs": [[40, 45], [61, 61]]}));
    }

    #[test]
    fn each_runner_is_measured_with_its_own_tool_or_says_what_to_give() {
        let p = |runner, whole: &str| Project {
            dir: String::new(),
            own: String::new(),
            runner,
            whole: whole.into(),
            package: None,
        };
        let to = Path::new("/t");
        let of = |r, w: &str| measure(&p(r, w), to).map(|m| m.command);
        assert_eq!(of(Runner::Go, "go test ./...").as_deref(), Ok("go test -coverprofile=/t/cover.out ./..."));
        assert!(
            of(Runner::Pytest, "python3 -m pytest -q").is_ok_and(|c| c.contains("--cov-report=xml:/t/coverage.xml"))
        );
        assert!(of(Runner::Cargo, "cargo test").is_ok_and(|c| c.starts_with("cargo llvm-cov ")));
        let m = measure(&p(Runner::Unittest, "python3 -m unittest"), to).expect("a tool");
        let there = measure(&p(Runner::Unittest, "python3 -m unittest discover -s tests"), to).expect("a tool");
        assert!(there.command.ends_with(" -m unittest discover -s tests"), "{}", there.command);
        assert!(m.command.ends_with("-m unittest"), "the tests' own exit code: {}", m.command);
        assert!(m.then.is_some_and(|t| t.ends_with("-o /t/coverage.xml")));
        assert!(of(Runner::Maven, "mvn").is_err_and(|e| e.contains("--report")));
    }
}
